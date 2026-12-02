# Workstream: Primary agent, Part 1 (My assistant)

```yaml
status: active
slug: primary-agent
current_phase: PA1
branch: feat/primary-agent
design_docs:
  - design/primary-agent.md            # PR #261, not yet on the lane branch
specs:
  - spec/features/primary-agent/1-primary-setting.md   # PA1, approved 2026-12-02 (PR #263)
  - spec/features/primary-agent/2-thread-tree-fields.md # PA2, approved 2026-12-02 (PR #262)
```

## Goal

Each person picks one agent as their assistant, and the operator sets a node default for everyone
who has not picked. `GET /v1/me` tells the app which assistant to open and says when it fell back.
The assistant can hand work to the person's other agents (depth one) and gets their reports back,
and the Squrell App opens on the assistant. Done means PA1 to PA4 are released to `main` with their
scenarios active and green.

## Out of scope

- Part 2: asking a colleague, people search, assignments for other users, background agents.
- Notifications of any kind in Part 1 (design §9 decision 5).
- Per-agent permission targets (`agent:<urn>`, `agents:*`) and a delegate broker (design §7).
- Changing agent access, Spaces or the allowed-models routes.

## Locked decisions

Do not re-litigate without editing this list.

1. No node default set: the app shows today's agent list (design §9 decision 4).
2. "You're on the default" is a flag on `/v1/me` (`stale`), not a notification (design §9 decision 5).
3. No per-agent permission targets; each agent's own policies apply (design §9 decision 1).
4. Cards are Jig cards; no new UI protocol (design §9 decision 2).
5. Delegations per task: default 4, `VAMD_MAX_DELEGATIONS_PER_TASK`; 24-hour queue limit (design §9 decision 3).
6. Agent access rule Hidden / Visible / Usable; Hidden answers like a missing URN (design/agent-access.md §2.3).
7. Visible but not usable is 403 `PermissionDenied` with prefix `agent_access_required:` (agent access A8),
   not the design's `agent_not_usable` (spec owner decision 1).
8. Default Space per agent is today's `default_space` row (design/vam-apps-spaces.md:853).
9. Both node routes need `brokers:admin`; org admins get 403 (spec decision 2).
10. `/v1/me` stays read-only: `spaceId` is left out until the default Space exists (spec decision 3).
11. A node default the caller cannot use counts as none; a stale pick is always kept (spec decisions 4, 5).
12. Missing Space, another user's Space and a shared App's Space all answer 404 with one message;
    the caller's Space bound to another agent is 409 `space_agent_mismatch:` (spec decision 6).
13. `label` is the latest released version's display name, else the caller's own draft's (spec decision 7).
14. Both PUTs require `Idempotency-Key` (spec decision 8).
15. CLI: `vam pa [set <agent> [--space <sp_id>] | clear]`, `vam node pa [set <agent> | clear]` (spec decision 9).
16. Listing "Squrell PA": id `squrell-pa`, agent `urn:vam:agent:hub.squrell.cloud/squrell/pa`, tag
    `squrell-pa-v1.0.0`, `access.default (org, everyone)`, `builtin:delegate_run: ask`, no connector; its
    PR merges only after every node runs the agent access release (spec decisions 10, 11).
17. Thread log v1 stays v1; `task_start` gains an additive `source` key (design §7; PA2 spec).
18. The origin field is `fromThreadId`, never `parentThread`; `parentThread` keeps meaning "the
    thread an upgrade continued" (design §4).
19. Older threads read as `person`; `created_via = 'grant'` reads as `schedule`; no parent backfill
    (design §3; PA2 spec owner decision 5 covers every grant-made thread).
20. All new response fields are additive; no route is added or removed (design §4).
21. Work outside chat decision 6 reads as "any run a person did not start" (design §7). In PA2 a run
    is person-started when `runs.source` IS NULL (`grants.rs:144`); `delegate:`/`report:` are PA3.
22. `task_start.source` for a schedule is `{kind: schedule, grantId}`; a scheduled run's user message
    reads `author.kind: you` with label `You`; an upgrade continuation copies its parent's origin
    (PA2 spec owner decisions 1 to 4).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

Done phase sections are deleted; git history keeps them.

| Phase | Name | Done |
|---|---|---|

### Phase list (design §8)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| PA1 | Primary agent setting: user and node columns, three routes, `primaryAgent` on `/v1/me`, stale fallback, CLI, Squrell PA listing | M | nothing | breakdown below, awaiting approval |
| PA2 | Thread tree fields: `origin`, `children`, `author`, `task_start.source` for person and schedule threads | S | nothing (beside PA1) | breakdown below, awaiting approval |
| PA3 | Delegation: `delegate_run`, child runs, loop guard, limit, report back, `vam.delegation` card, receipts | L | PA2; fix-card lane on `main` | not drafted |
| PA4 | Squrell App, My assistant: settings, open on the assistant, badge, "Started from here", author labels, stale banner | M | PA1 to PA3 JSON frozen | not drafted |

### Phase PA1 — Primary agent setting

**Goal:** a member picks an assistant, the operator sets a node default, `GET /v1/me` returns the
right one with `source` and `stale`; CLI for both; the Squrell PA listing ready in vam-marketplace.  
**Depends on:** none (lane base `feat/primary-agent`).  
**Plan:** approved by Roshan 2026-12-02 with every default below (questions 1 to 5 settled as recommended).  
**Exit:** S1 to S8 `active` and green in CI; PA-R1 and PA-R8 unit tests green; PA-R31 green in
vam-marketplace CI (PR open, held, see W4).

#### Code map (verified on `feat/primary-agent` at 1f109d5)

- `users` schema and `ALTER TABLE users ADD COLUMN` pattern: `users.rs:464`, `:1324-1358`.
- `node_operator_settings` (single row `id`), add-column and get/set pattern: `allowed_models.rs:50-70`, `:215-300`.
- Operator route pattern (`brokers:admin` on PUT, `require_idempotency_key`): `api/allowed_models.rs:46-56`.
  Its GET uses `node:read`; ours uses `brokers:admin` (decision 9). Routes registered in `api/mod.rs:135,174`.
- `GET /v1/me`: `api/me.rs:30-66`; `GetMeResponse` is a proto message (`proto/vam/v1/orchestrator.proto:742`,
  last field 9), served through `json_response`; OpenAPI `docs/api/openapi.yaml:96`, schema `:5644`.
  Proto change forces the workspace tier and the baseline (`cargo run -p vam-spec --example generate_baseline`).
- Access rule: `agent_access_on` (`agent_access.rs:250`) returns Usable for a URN with no policy row,
  including one that does not exist, so existence is checked first. `get_agent_record_visible`
  (`catalog.rs:978-997`) does existence + rule with the `catalog_not_found("agents", urn)` text
  (equal for hidden and missing by construction). `refusal` / `AgentAccessRequired` 403: `agent_access.rs:280`, `api/error.rs:102`.
- Spaces: `get_space` owner-scoped 404 (`spaces.rs:349`); `space_for_route` adds the shared-App 404
  (`spaces.rs:775-790`). `default_space` creates on first use (`INSERT OR IGNORE`, `spaces.rs:376-405`),
  so `/v1/me` needs a read-only lookup of the same row (`default_key` `released`|`draft`).
- Refusal prefixes: `refuse(code, advice)` (`grants.rs:132`); `Conflict` maps to 409 (`api/error.rs:71`).
  No `OrchestratorError` maps to 422 today; `api/threads.rs:125` builds a 422 `ApiError` directly.
- CLI: `Commands` (`vam-cli/src/main.rs:30`), `NodeCmd` (`cmd/node.rs:8`), short-name resolution
  `access::resolve_agent` (`cmd/access.rs:313`, URN or last URN segment through browse), refusal hints
  `http_error.rs:232`, `:407`.
- e2e: `identity-request` always sends an `Idempotency-Key` on writes (`vam-e2e/src/identity.rs:818`);
  node model settings are restored at cleanup through `node_models_touched` (`engine.rs:452-470`);
  `org-administrator` is OrgAdmin without the operator key; `org-admin` is the bootstrap key (`brokers:admin`).
  The vendored `marketplace-squrell` fixture must not be edited by hand.

#### Scenario delta (design/scenarios.md §9)

All new, layer `process`, `needs: process`. PA-R1 and PA-R8 are unit-test proven (PA-1.1, PA-1.3);
PA-R31 is proven by vam-marketplace CI (W4). Two spec candidates are merged: R13's
`an-assistant-pick-of-a-hidden-agent-answers-like-a-missing-one` into S4, and R22/R23's
`the-node-default-assistant-must-be-a-released-agent` into S5 (W0 records the Scenario-line change
in the spec's change table, class A).

| # | Scenario | Change | Proves | Given | Why |
|---|---|---|---|---|---|
| S1 | `the-node-default-assistant-applies-until-a-member-picks-their-own` | new | PA-R2, R3, R4 | `org-admin`, `org-member`, `agent-plain`, a second released agent piece | no default: absent; default: `source: node`, `spaceId` absent until a chat makes the default Space; restricted default: absent; pick wins |
| S2 | `a-member-sets-their-assistant-and-sees-it-on-their-identity` | new | PA-R5, R10, R11, R12, R24 (member) | `org-admin`, `org-member`, `agent-plain`; a Space from `POST /v1/spaces` | set with and without `spaceId`, clear back to node default and to none, PUT without key 400 |
| S3 | `a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick` | new | PA-R6, R7, R9 | `org-admin`, `org-member`, `agent-plain`, second released agent | admin restricts the pick: node default `stale: true`; no default: absent; access back: `source: user` |
| S4 | `an-assistant-pick-is-refused-for-an-agent-or-space-the-member-may-not-use` | new (absorbs R13 candidate) | PA-R13, R14, R15, R16 | `org-admin`, `org-member`, `org-publisher` (owner of a foreign Space), `agent-plain`, second released agent | hidden and missing 404 with equal message; `(org, approval)` 403 `agent_access_required:`; foreign, missing Space 404; own Space of another agent 409 `space_agent_mismatch:`; `/v1/me` unchanged after each |
| S5 | `the-operator-sets-the-node-default-assistant` | new (absorbs R22/R23 candidate) | PA-R17 to R23, R24 (node) | `org-admin`, `org-administrator`, `org-member`, `agent-plain`, `agent-inline-probe` (a `put-draft`, never released) | GET null, PUT, GET label, clear; org admin and member 403 on both; missing 404; draft-only 422 `not_released:`; no key 400; default unchanged after each refusal |
| S6 | `a-member-picks-their-assistant-from-the-cli` | new | PA-R25, R26, R27 | `org-admin`, `org-member`, `agent-plain`, second released agent; `root: version/empty` | `vam pa` none, `vam pa set <urn> --space`, `vam pa` shows source and stale, `vam pa clear` shows the node default |
| S7 | `the-operator-sets-the-node-default-assistant-from-the-cli` | new | PA-R28, R29, R30 | `org-admin`, `agent-plain` | `vam node pa` none, `set`, show, `clear` |
| S8 | `an-installed-assistant-listing-becomes-every-members-default` | new | PA-R32 | `org-admin`, `org-member`, `marketplace-assistant` (new piece and fixture) | add, refresh, install a PA listing with `(org, everyone)`, set it as node default, member sees `source: node` with the listing's label; builds on `a-marketplace-listing-sets-the-access-of-the-agents-it-installs` |

Each scenario's first product step must need a new route to answer 200 (a set or a read of
`primaryAgent`), so a missing route's 404/405 never passes a refusal step early. Short names in
`vam pa set` are not literal in e2e (URNs carry the run tag): S6 passes the URN; short-name resolution
is the existing `resolve_agent`, covered by unit tests.

#### Items

- [x] **PA-1.0** (W0, harness and scenarios; PA-R2 to R7, R9 to R30, R32): S1 to S8 as `pending` with
  `expectFail: { step, class: product }`; world piece `e2e/world/marketplace-assistant.yaml` and fixture
  `e2e/world/fixtures/marketplace-assistant/` (admin-added, its own publisher domain, one listing of one
  released agent with `access.default (org, everyone)` and `builtin:delegate_run: ask`, shape copied
  from `marketplace-access`); runner: `identity-request` can omit the `Idempotency-Key` header
  (`identity.rs`, `check.rs`), and a scenario that touches `/v1/node/primary-agent` gets a cleanup
  that clears the node default with the bootstrap key, before the marketplace reset, tolerating
  404/405 while the route is missing (`engine.rs`, mirrors `node_models_touched`); `e2e/README.md`
  lines for both; spec Scenario lines for R13, R22, R23 and a change-table row.
  Check: `scripts/e2e/run.sh --scenarios <S1..S8>` all fail at the named step, class `product`;
  `cargo test -p vam-e2e`.
- [x] **PA-1.1** (W1; PA-R1): nullable `users.primary_agent_urn`, `users.primary_space_id`
  (`users.rs`), `node_operator_settings.default_primary_agent_urn` (`allowed_models.rs`); store
  get/set for the user pair (written together, cleared together) and the node default. Unit test
  `primary_agent_columns_are_added_and_read_null` on an existing database.
- [x] **PA-1.2** (W1; contract of PA-R2 to R24): proto `PrimaryAgent {agent_urn, label, space_id
  (optional), source, stale}`, `GetMeResponse.primary_agent = 10`, request/response messages for the
  three routes; baseline regenerated; `docs/api/openapi.yaml` (`GetMeResponse.primaryAgent`,
  `PrimaryAgent` with `spaceId` optional, `PUT /v1/me/primary-agent`, `GET|PUT /v1/node/primary-agent`
  with `agentUrn: null`, the 400/403/404/409/422 answers).
- [x] **PA-1.3** (W2; PA-R2 to R9): one resolver (new `primary_agent.rs`) used by `GET /v1/me` and
  both PUT answers: stored pick usable for the caller → `source: user`; else usable node default
  (`stale` true when a pick or stored Space exists); else absent. Pick never rewritten on read.
  `label` per decision 13; `spaceId` = stored Space, else a read-only lookup of the agent's default
  Space (new non-creating function beside `default_space` in `spaces.rs`), absent when none.
  Files: `primary_agent.rs`, `spaces.rs`, `api/me.rs`. Unit tests per branch, including
  `me_primary_falls_back_when_the_space_is_gone` (PA-R8).
- [x] **PA-1.4** (W2; PA-R10 to R16, R24): `PUT /v1/me/primary-agent` (`api/me.rs` or new
  `api/primary_agent.rs`, `api/mod.rs`): key required (presence, as allowed-models); empty
  `agentUrn` clears both; agent through `get_agent_record_visible` (404 equal text, 403
  `agent_access_required:`); `spaceId` through `space_for_route` (404) then binding check
  (409 `Conflict` with `refuse("space_agent_mismatch", …)`); nothing stored on any refusal; 200
  answers the resolver's `primaryAgent` (absent when none).
- [x] **PA-1.5** (W1; PA-R17 to R24, R32): `GET|PUT /v1/node/primary-agent` (new
  `api/node_primary_agent.rs` or beside `api/allowed_models.rs`, `api/mod.rs`): `brokers:admin` on
  both; GET `{agentUrn, label}` or `{agentUrn: null}`; PUT key required, empty clears, missing 404,
  no released version 422 `not_released:` (a direct `ApiError` as `api/threads.rs:125`, or a new
  error variant mapped once in `api/error.rs`); default unchanged on refusal.
- [x] **PA-1.6** (W3; PA-R25 to R27): `vam pa`, `vam pa set <agent> [--space <sp_id>]`, `vam pa clear`
  (new `cmd/pa.rs`, `main.rs`), `<agent>` through `access::resolve_agent`; human and `--json`
  output; hints for `space_agent_mismatch:` and `not_released:` in `http_error.rs`; unit tests for
  formatting and hints.
- [x] **PA-1.7** (W3; PA-R28 to R30): `vam node pa [set <agent> | clear]` (`cmd/node.rs`); docs: the
  routes in `docs/src/content/docs/orchestrator/api.md`, the CLI and `/v1/me` field on the page that
  documents `vam agent add` (W3 picks it), no new page.
- [ ] **PA-1.8** (W4, squrell-inc/vam-marketplace; PA-R31): listing `squrell-pa` per decision 16:
  index entry, `listings/squrell-pa/agents/pa/agent.json` (instructions do not promise delegation),
  tag `squrell-pa-v1.0.0`, README row. Check: `vam catalog validate . --strict` and
  `.github/workflows/validate.yml` green. The vendored `marketplace-squrell` fixture is re-copied
  only after this merges, outside PA1.

#### Waves

Scenario sets: S-all = S1..S8 ids above. Regression adds: R-me =
`password-change-needs-an-idempotency-key,members-with-the-same-email-local-part-get-their-own-namespaces`;
R-mkt = `a-marketplace-listing-sets-the-access-of-the-agents-it-installs`;
R-node = `node-default-model-applies-when-nothing-is-named`;
R-cli = `a-member-browses-requests-and-leaves-an-agent-from-the-cli`.

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|
| 0 | PA-1.0 | none (S1..S8 red, right reason) | vam | Sonnet low | 60 min | approval | `CI: scenarios=<S-all>,<R-me>,<R-mkt>` | [x] | PR #267 |
| 1 | PA-1.1, 1.2, 1.5 | S5 | vam | Sonnet medium (migration, proto and baseline, two new routes) | 90 min | 0 | `CI: scenarios=<S-all>,<R-node>,<R-me> tests=workspace` | [x] | #269 |
| 2 | PA-1.3, 1.4 | S1, S2, S3, S4, S8 | vam | Sonnet medium (new route, resolver logic the plan cannot fully pin; not high: it reuses the frozen access and Space helpers and adds no new boundary) | 120 min | 1 | `CI: scenarios=<S-all>,<R-me>,<R-mkt>` | [x] | #273 |
| 3 | PA-1.6, 1.7 | S6, S7 | vam | Sonnet low (one crate, existing CLI patterns) | 60 min | 2 | `CI: scenarios=<S-all>,<R-cli>` | [x] | #275 |
| 4 | PA-1.8 | none in VAM (vam-marketplace CI) | vam-marketplace | Sonnet low | 30 min | 2 (routes frozen); **merge held until every node runs the agent access release** | none in VAM; repo CI `validate.yml` | [x] (held) | vam-marketplace #25 |

W4 opens its PR "Do not merge" into its own branch in squrell-inc/vam-marketplace; it may open
any time after W2, and the orchestrator merges it only on the owner's word once every node runs the
agent access release (vam-marketplace README.md:63-64: an index with `access` breaks older nodes).
Phase close does not wait for the merge, only for its CI.

#### Open questions (each with a default)

1. **Bootstrap key with no user row** (`api/me.rs:42` already tolerates it on read). Default: `/v1/me`
   resolves the node default only; `PUT /v1/me/primary-agent` answers 403 `PermissionDenied`
   ("needs a user account"), like `change_my_password` refuses keys; unit test, no scenario.
2. **Space with no agent bound** (`default_space` and grants allow `agent_urn` NULL). Default: 409
   `space_agent_mismatch:`, it is not bound to the named agent; nothing stored.
3. **Which default Space** for `spaceId` (`default_key` `released` or `draft`). Default: the
   `released` default Space; the `draft` one only when the agent's only version the caller sees is
   their own draft (matches decision 13's label rule).
4. **Idempotency-Key replay.** Default: presence only, as `PUT /v1/node/allowed-models`; both PUTs set
   a value, so a retry gives the same state and answer; no replay table.
5. **Scenario merge** (R13 into S4, R22/R23 into S5). Default: accept; W0 edits the three Scenario
   lines and adds a class A row to the spec's change table.

**Phase close:** S1..S8 active and green; unit suites on the merged base; W4 CI green and held;
release; team checklist written here from S1..S8 (playbook §6).

**Status:** verified 2026-12-02. PA-R1..R30 and R32 `met`; S1..S8 active and green in CI on #275;
R31 proven by vam-marketplace #25 `validate` green, its merge held until every node runs the agent
access release (draft, "Do not merge"). Whole-phase spec review done, spec set to `status: verified`.
Ready for /release with the lane, or the next phase (PA3 needs PA2, done; PA4 needs the JSON frozen).
Owner-approved scenario fix in #273: S1/S3 restore access with `mode: everyone` (open leaves the agent
listed, not usable).

**Team checklist — Phase PA1** (about 10 minutes; CLI or `curl` only)

Setup: deploy vamd and the `vam` CLI from `feat/primary-agent` (no new env vars; three nullable
columns are added on start). You need the operator key (`brokers:admin`), one org admin and one
member, and two released agents the member may use.

1. Operator: `vam node pa`. **See:** `Node default: none`.
2. Member: `vam pa`. **See:** `No assistant set`.
3. Operator: `vam node pa set <agent A>`. Member: `vam pa`. **See:** agent A, its label, `source node`, `stale false`.
4. Org admin: `vam node pa set <agent B>`. **See:** a 403 refusal; the node default is still A.
5. Member: `vam pa set <agent B>`, then `vam pa`. **See:** agent B, `source user`.
6. Org admin restricts agent B (Agents, access: restricted). Member: `vam pa`. **See:** agent A, `source node`, `stale true`.
7. Org admin opens agent B to everyone again. Member: `vam pa`. **See:** agent B, `source user`, `stale false` (the pick was kept).
8. Member: `vam pa set <a hidden agent's URN>` and `vam pa set urn:vam:agent:x/y/missing`. **See:** the same not-found message for both.
9. Member: `vam pa clear`. **See:** it now shows agent A from the node default. Operator: `vam node pa clear`; member `vam pa` shows `No assistant set`.

Report: pass, or the step number with the CLI output or a screenshot.

### Phase PA2 — Thread tree fields

**Goal:** every thread a person or a schedule starts carries `origin`, the thread read carries
`children: []`, user-side messages carry `author`, and each `task_start` names its `source`, so PA3
only adds writers for sub-agent threads and reports and PA4 can read frozen JSON.  
**Depends on:** none (beside PA1; no shared files except `api/mod.rs`, different functions).  
**Spec:** `spec/features/primary-agent/2-thread-tree-fields.md` (approved 2026-12-02, PA-R101 to R115).  
**Plan:** approved 2026-12-02 by Roshan, all open-question defaults accepted.  
**Exit:** the six scenarios below `active` and green in CI; the unit tests named in PA-R101, R102,
R105, R111 green; every PA-R1xx `Status: met`; the regression set green.

#### Code map (verified on `feat/primary-agent`)

- `threads` table: `spaces.rs:214-223` (CHECK on `created_via` only), add-column pattern
  `add_column_if_missing` `spaces.rs:239-257`; `ThreadRow` `:134-149`, `THREAD_COLUMNS` `:155`,
  `thread_from_row` `:178-191` (only constructor of `ThreadRow`).
- The only production thread writers: `create_thread` (`spaces.rs:540-563`), called by
  `resolve_place` with `"run"` (`spaces.rs:828-833`, a person's chat) and by grant issuance with
  `"grant"` (`grants.rs:565`); and `continue_thread_fresh` (`spaces.rs:666-689`), which writes
  `created_via = 'api'` and `parent_thread`. Upgrade continuation is called from `api/run_start.rs:389`.
  Test-only callers: `spaces.rs:897-976`, `space_upgrade.rs:400-458`, `grants.rs:785`.
- Space read: `get_space` → `space_response` (`api/spaces.rs:89-145`), thread entries built by hand
  at `:120-134` from `list_thread_rows` (`spaces.rs:726`).
- Thread read: `get_thread` (`api/threads.rs:454-502`); its `name` already reads the row
  (`:483-488`); `empty_loaded` (`:511-531`) serves a grant thread with no log and is reached from
  `get_thread` (`:474`) and `list_messages` (`:593`), so fields added in `get_thread` after `:476`
  cover both paths. `parentThread` comes from log meta (`meta_json` `:158-170`).
- Messages: `list_messages` (`api/threads.rs:571-...`) builds candidates three ways: legacy turns
  (`legacy_records` `:233-252`), `view=context` (`assemble_context`, `:604-621`) and `view=all`
  (`record_json` `:190-229`, used nowhere else). Summary header: `vam_spec::compaction::SUMMARY_HEADER`
  (`vam-spec/src/compaction.rs:16`; `is_summary_message` `:120` takes a `ChatMessage`, not a `LogMessage`).
  `SUMMARY_LANE = "summary"` (`:18`). Tool results are role `tool` (`thread_log.rs:280-288`).
- `task_start`: `ThreadRecorder::record_task_start(prompt, model, agent_digest, resumed)`
  (`thread_recorder.rs:710-749`, body keys are snake_case, `json!` free-form, no struct); call sites
  `api/mod.rs:3146` (`run_lifecycle`), `api/mod.rs:4735` (`resume_run_after_hitl_decision`),
  `api/resume_run.rs:484` (`run_on_new_session`); test callers `thread_recorder/tests.rs` (10) and
  `session_end.rs:1836`. Log version `LOG_VERSION = 1` (`vam-storage/src/thread_log.rs:50`);
  `task_start` bodies are read only for `system_sha256`/`tools_sha256` (`thread_log/read.rs:386-394`).
- Run source: `run_source(run_id)` (`grants.rs:144-163`, NULL for a person); written as
  `broker:<id>` (`api/run_start.rs:43-47`). Grant id of a triggered run: `run_requests.grant_id`,
  written by `record_run_request_for` (`run_facts.rs:305-331`, called at `api/run_start.rs:723`,
  before `run_lifecycle` is spawned at `:822`; a failure there is only logged), read in
  `run_facts()` as `TriggerFact.grant_id` (`run_facts.rs:595-610`).
- `DELEGATE_RUN_SOURCE = "broker:vam.delegate"`, `REPORT_RUN_SOURCE_PREFIX` (`notifications.rs:25-28`): untouched.
- OpenAPI: `GET /v1/spaces/{id}` `docs/api/openapi.yaml:3207-3217` has **no response schema** today
  ("The Space."); thread read `:3805-3869` and messages `:3871-...` have inline schemas.
  SDK types: `sdk/typescript` `npm run gen` / `check:gen` (`package.json:31-32`), run by the `sdk`
  job on every non-draft PR (`rust.yml:236-253`), so any `openapi.yaml` edit commits a regenerated
  `src/generated/openapi.d.ts`.
- Docs that name these fields: `storage/turn-commits.md:112` (`task_start` row),
  `orchestrator/space-upgrade.md:55` (`parentThread`, `continuedBy`).
- e2e: `expect: { thread }` checks only role + text (`vam-e2e/src/scenario.rs:989-997`,
  `engine.rs:2398`); `identity-request` `fields` picks an array element by a top-level
  `key=value` (first match only, `engine.rs:2714-2731`), so it cannot say "every user message" or
  read `message.role`. The upgrade marks a thread that has no recorded tool call
  (`spaces.rs:605-646`), so the continued-thread scenario needs no skill call in the scheduled run.

#### Scenario delta (design/scenarios.md §9)

All new, layer `process`, `needs: process`. Ids verbatim from the spec.

| # | Scenario | Change | Proves | Given | Why |
|---|---|---|---|---|---|
| T1 | `a-person-thread-reads-as-person-origin` | new | PA-R103, R106, R107, R108 | `org-admin`, `agent-with-builtins` | person chat → Space read `threads.0.origin.kind: person`, no `fromThreadId`; thread read `origin.kind: person`, `children` present and empty |
| T2 | `a-scheduled-thread-reads-as-schedule-origin` | new | PA-R104, R106, R107, R108, R112 | `org-admin`, `agent-with-schedule-tools`, `schedule-broker` | thread read before the fire (the `empty_loaded` path) and after; Space read `threads.name=<thread>.origin.kind: schedule`; scheduled user message `author.kind: you` |
| T3 | `a-person-task-start-names-the-person-source` | new | PA-R109 | `org-admin`, `agent-with-guarded-tool` | chat, approve, resume: every `task_start` (first and resumed) has `detail.source.kind: person` |
| T4 | `a-scheduled-task-start-names-the-schedule-source` | new | PA-R110 | `org-admin`, `agent-with-schedule-tools`, `schedule-broker` | after `wait-scheduled-run`, the run's `task_start` has `detail.source.kind: schedule` and `detail.source.grantId` contains `rg_` |
| T5 | `a-continued-thread-keeps-its-origin` | new | PA-R115 | `org-admin`, **new** `agent-with-schedule-tools-and-toolchain-skill` (requires `schedule-broker`, `skill-toolchain`), `schedule-broker` | scheduled run replies text only; drop the skill (`edit-agent-draft`, `release-agent` 1.1.0, `POST /v1/spaces/{sp}/agent-version`); `chat { thread: { id: latest } }` lands in a new thread that reads `origin.kind: schedule` |
| T6 | `a-persons-message-reads-as-theirs` | new | PA-R112 | `org-admin`, `agent-with-builtins` | two messages (second `thread: continue`) with a tool call; user records `author.kind: you`, `author.label: You`; assistant and tool records `author` absent |

Unit-proven, no scenario: PA-R101, R102, R105, R111 (plus its existing scenario), R114 (no CI check).

**Must stay green** (regression set, all exist in `e2e/scenarios/`):
`thread-history-lists-tool-results` (R111), `thread-that-used-a-removed-tool-continues-in-a-new-thread`,
`thread-is-reached-by-its-id`, `space-and-thread-can-be-renamed-in-place` (R113), plus
`approval-suspends-and-resumes` and `triggered-run-resumes-like-a-chat-run` (both resume paths and a
non-schedule `broker:` source), `scheduled-message-runs-at-its-time` and
`schedule-for-a-new-workspace-runs-there` (grant thread writer), `follow-up-after-compaction`
(summary message in `view=context`).

#### Items

- [x] **PA-2.0** (W0, harness and scenarios; no requirement flips): T1 to T6 as `status: pending`
  with `expectFail: { step, class: product }`; new world piece
  `e2e/world/agent-with-schedule-tools-and-toolchain-skill.yaml` (rules of `agent-with-schedule-tools`
  plus the `skillRefs` and skill rules of `agent-with-toolchain-skill`). Two runner expects in
  `vam-e2e` (`scenario.rs`, `engine.rs`, `check.rs`, README lines), reading the latest run's thread
  as the identity that started it:
  `expect: { thread-records: { kind, role, view, fields } }` (every record of `kind`, and of
  `message.role` when given, must match `fields` with the usual matchers incl. `absent`; at least one
  such record must exist; waited like `expect: thread`), and
  `expect: { thread-info: { fields } }` (`GET /v1/workspaces/{ws}/threads/{thread}`).
  The pre-fire read in T2 uses `identity-request` with `remember` (`/v1/spaces` → `spaces.0.spaceId`,
  `/v1/spaces/{{sp}}` → `threads.name=<thread>.threadId`). T2 and T4 use a relative `once` of
  `PT20S` so the pre-fire reads land before the fire.
  Red for the right reason (`scripts/e2e/run.sh --scenarios <T1..T6>`, class `product`):
  T1 at the first Space-read `origin.kind` check; T2 at the pre-fire Space or thread read
  `origin.kind: schedule`; T3 at the first `thread-records` `kind: task_start` check; T4 at the
  `task_start` `detail.source.kind: schedule` check; T5 at the final `thread-info` `origin.kind`;
  T6 at the `thread-records` user `author.kind` check. Any earlier failure (harness, arrange, no
  scheduled run) is wrong. Check also: `cargo test -p vam-e2e`, `cargo run -p vam-e2e -- check`.
- [x] **PA-2.1** (W1; PA-R101, R102, R105): five nullable TEXT columns via `add_column_if_missing`
  after `spaces.rs:257` (no CHECK, no backfill, no rewrite); `ThreadRow` gains the five fields,
  `THREAD_COLUMNS` and `thread_from_row` extended; an `OriginKind` enum (`person`, `sub_agent`,
  `schedule`) with a strict parse for writes and a read that falls back to PA-R105
  (`created_via = 'grant'` → `schedule`, else `person`) for NULL or unknown values, never writing the
  row. Fix the hand-built `threads` table in the `space_upgrade.rs:371` test if it breaks. Unit tests:
  `thread_origin_columns_added_without_rewrite`, `origin_kind_checked_in_the_store_path`,
  `legacy_thread_rows_read_origin_from_created_via` (all in `spaces.rs` tests).
- [x] **PA-2.2** (W1; PA-R103, R104, R115): `create_thread` writes `origin_kind` (`person` from
  `resolve_place`, `schedule` from `grants.rs:565`; other four NULL), either from an explicit argument
  or derived from `created_via`, the wave picks; `continue_thread_fresh` (`spaces.rs:666-689`) copies
  the five columns of the old row, or writes the PA-R105 reading of the old row when its
  `origin_kind` is NULL; the early-return branch for an existing `continued_by` is unchanged. Unit
  tests for each writer and the copy, incl. a NULL-origin grant parent. Turns green T5 (with PA-2.3).
- [x] **PA-2.3** (W1; PA-R106, R107, R108, R113): Space read entries (`api/spaces.rs:120-134`) add
  `origin: {kind}` beside the unchanged `freshStart`, `parentThread`, `continuedBy`; `get_thread`
  (`api/threads.rs`) adds `origin` (row's reading, or `{kind: person}` when no `threads` row) and
  `children: []`, after the `empty_loaded` fallback so a grant thread with no log gets both;
  `parentThread` from log meta untouched. No `from*`/`startedBy` keys are written (always NULL in
  PA2). Turns green T1, T5. Check: R-thread regression set.
- [x] **PA-2.4** (W2; PA-R109, R110, R111): `record_task_start` takes the task source (an
  `Option<serde_json::Value>` or small enum, wave's choice) and inserts `source` when present; one
  store helper resolves it from the run: `runs.source` NULL → `{kind: person}`;
  `broker:vam.schedule` → `{kind: schedule, grantId}` with `grantId` from `run_requests.grant_id`;
  any other non-NULL value → none. Used at `api/mod.rs:3146`, `api/mod.rs:4735`,
  `api/resume_run.rs:484`; test callers updated. Log stays v1. Unit tests: recorder writes each kind,
  the helper per source value, and in vam-storage
  `task_start_with_and_without_source_reads_as_v1` (`thread_log/tests.rs`: mixed log verifies `ok`,
  both bodies served as written). Docs: `storage/turn-commits.md:112` names `source`. Turns green T3, T4.
- [x] **PA-2.5** (W3; PA-R112): `author: {kind: "you", label: "You"}` on main-lane `message`
  records with role `user` in `view=all` (`record_json` or after it in `list_messages`), on user
  messages of `view=context` except the one whose first text starts with `SUMMARY_HEADER`, and on
  legacy user turns (`legacy_records`); never on `compaction` records, summary-lane records, or other
  roles. Unit tests in `api/threads.rs` tests for each view, the summary message and a summary-lane
  instruction. Turns green T6, T2.
- [x] **PA-2.6** (W3; PA-R114): `docs/api/openapi.yaml` components `ThreadOrigin`
  (`kind` enum `person|sub_agent|schedule`, optional `fromSpaceId`, `fromThreadId`, `fromRunId`,
  `startedBy {agentUrn, label}`), `ThreadChild` (design §4 keys, `state` enum of six), `MessageAuthor`
  (`kind` enum `you|your_agent`, optional `agentUrn`, `label`); a response schema for
  `GET /v1/spaces/{id}` whose `threads[]` lists today's keys plus `origin`; `origin`, `children` on
  the thread read; `author` on message records; `task_start` `detail.source` (`person`,
  `schedule` with `grantId`) in the messages description. `cd sdk/typescript && npm run gen` and
  commit `openapi.d.ts`; `npm run check:gen && npm run typecheck`. Docs:
  `orchestrator/space-upgrade.md:55` one sentence that the continuation keeps its origin.

Each wave PR sets its items' requirements to `Status: met` in the spec (and flips its scenarios to
`active`).

#### Waves

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PA-2.0 | none (T1..T6 red, right reason) | none | vam | Sonnet low | 60 min | approval | `CI: scenarios=a-person-thread-reads-as-person-origin,a-scheduled-thread-reads-as-schedule-origin,a-person-task-start-names-the-person-source,a-scheduled-task-start-names-the-schedule-source,a-continued-thread-keeps-its-origin,a-persons-message-reads-as-theirs,thread-history-lists-tool-results,scheduled-message-runs-at-its-time` | [x] | #265 |
| 1 | PA-2.1, 2.2, 2.3 | T1, T5 | PA-R101 to R108, R113, R115 | vam | Sonnet medium (schema migration plus two routes) | 90 min | 0 | `CI: scenarios=a-person-thread-reads-as-person-origin,a-continued-thread-keeps-its-origin,a-scheduled-thread-reads-as-schedule-origin,thread-that-used-a-removed-tool-continues-in-a-new-thread,thread-is-reached-by-its-id,space-and-thread-can-be-renamed-in-place,scheduled-message-runs-at-its-time,schedule-for-a-new-workspace-runs-there` | [x] | #266 |
| 2 | PA-2.4 | T3, T4 | PA-R109, R110, R111 | vam | Sonnet medium (crosses vam-orchestrator and vam-storage; touches the run start and both resume paths) | 90 min | 1 | `CI: scenarios=a-person-task-start-names-the-person-source,a-scheduled-task-start-names-the-schedule-source,thread-history-lists-tool-results,approval-suspends-and-resumes,triggered-run-resumes-like-a-chat-run,scheduled-message-runs-at-its-time` | [x] | #268 |
| 3 | PA-2.5, 2.6 | T6, T2 | PA-R112, R114 | vam | Sonnet low (one route file, the spec and SDK regen) | 60 min | 2 | `CI: scenarios=a-persons-message-reads-as-theirs,a-scheduled-thread-reads-as-schedule-origin,a-person-thread-reads-as-person-origin,follow-up-after-compaction,thread-history-lists-tool-results` | [x] | #270 |

T2 stays red through W1 and W2 (it also asserts `author`); it is in W1's CI line to show it moves
past the origin steps (red at the `author` step, not earlier).

#### Open questions (each with a default)

1. **Scheduled run with no recorded grant id.** `record_run_request_for` failing is only logged
   (`api/run_start.rs:723`), so `run_requests.grant_id` can be missing for a `broker:vam.schedule`
   run. Default: write no `source` key and log a warning (never a `schedule` source without
   `grantId`); OpenAPI keeps `grantId` required for `schedule`.
2. **Grant threads from other brokers.** Every grant-made thread reads `schedule` (owner decision
   5), but PA-R110 writes no `task_start.source` for a non-schedule `broker:` run (e.g. the e2e
   trigger test broker). Default: follow the spec as written; no scenario asserts the mix.
3. **Key casing.** `task_start` body keys are snake_case (`agent_digest`, `head_before`); the spec's
   `grantId` is camelCase. Default: `grantId` exactly as the spec and design say.
4. **Space read has no OpenAPI schema today.** Default: PA-2.6 adds one that documents only the
   keys served today plus `origin` (documentation, not a route change).
5. **Runner additions in W0** (`thread-records`, `thread-info`). Default: add them; the fallback,
   `identity-request` with fixed record indexes, is brittle across mock replies and cannot read
   `message.role`.
6. **Pre-PA2 continuation threads** (`created_via = 'api'`, NULL origin, parent a grant thread)
   read `person` by PA-R105. Default: accept; no backfill (locked decision 19).

**Phase close:** T1..T6 active and green; unit suites on the merged base; release; team checklist
written here from T1..T6 (playbook §6).

**Status:** verified 2026-12-02. All PA-R101..R115 `met`, T1..T6 active and green in CI on #270,
whole-phase spec review clean, spec set to `status: verified`. Ready for /release with the lane
(or the next phase, PA3, which depends on PA2).

**Team checklist — Phase PA2** (about 10 minutes; app, CLI or `curl` only)

Setup: deploy vamd from `feat/primary-agent` (no new env vars; the five `threads` columns are added
on start). Have one member with an agent that has a guarded tool and the schedule tools.

1. Chat with the agent in a new thread. `GET /v1/spaces/{id}`: that thread shows `origin.kind: person`
   and no `fromThreadId`. **See:** `origin`.
2. `GET /v1/workspaces/{ws}/threads/{thread}`: `origin.kind: person` and `children: []`.
3. `GET .../threads/{thread}/messages`: each of your messages has `author: {kind: you, label: You}`;
   assistant and tool records have no `author`.
4. Trigger an approval, approve it, then read messages with `view=all`: every `task_start` record has
   `detail.source.kind: person` (the first and the resumed one).
5. Ask the agent to schedule a one-off message in a new thread a minute ahead. Before it fires, read the
   thread: `origin.kind: schedule`, `children: []`.
6. After it fires: its `task_start` has `detail.source: {kind: schedule, grantId: rg_...}`, and the
   scheduled message reads `author.kind: you`.
7. Open an older thread made before this deploy: it still loads, with `origin.kind: person`
   (or `schedule` if a schedule made it), and its history is unchanged.

Report: pass, or the step number with the response body or a screenshot.

## Explicitly later

- Re-copying the vendored `marketplace-squrell` fixture once `squrell-pa` merges.
- Part 2 assignments and people search (README backlog row "Primary agent").

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-02 | PA1 | Tracker opened; PA1 breakdown drafted (8 scenarios, 5 waves), awaiting approval |
| 2026-12-02 | PA2 | PA2 breakdown drafted (6 scenarios, W0 + 3 build waves), awaiting approval |
| 2026-12-02 | PA1 | Plan approved; #264 tracker merged. W0 #267 merged: 8 pending scenarios, runner can omit Idempotency-Key, node default cleanup. Green 0, red 8 (right reason), fix cycles 0 (one review tightening), about 40 min |
| 2026-12-02 | PA1 | W1 #269 merged: columns, proto/openapi contract, GET/PUT /v1/node/primary-agent (R1, R17-R23 met). Green 1 (+3 regression), red 7 (right reason), fix cycles 2 (openapi YAML quote, route-sweep path moved to W2), about 60 min |
| 2026-12-02 | PA1 | W2 #273 merged: resolver on /v1/me, PUT /v1/me/primary-agent (R2-R16, R24, R32 met). Green 6 (+3 regression), red 2 (right reason), fix cycles 1 (stale always present, owner-approved access fix in S1/S3), about 70 min |
| 2026-12-02 | PA1 | W3 #275 merged: vam pa, vam node pa, hints, docs (R25-R30 met). W4 vam-marketplace #25 open, validate green, held. Phase verified: green 8/8 (+ regression), red 0, fix cycles 3 total, phase wall time about 4 h |
| 2026-12-02 | PA2 | W0 #265 merged: 6 pending scenarios + thread-records/thread-info expects. Green 0, red 6 (right reason), fix cycles 0, about 30 min |
| 2026-12-02 | PA2 | W1 #266 merged: origin columns, origin/children on Space and thread reads (R101-R108, R113, R115 met). Green 2 (+4 regression), red 4 (right reason), fix cycles 0, about 20 min |
| 2026-12-02 | PA2 | W2 #268 merged: task_start source person / schedule+grantId (R109-R111 met), strict origin writes. Green 2 (+4 regression), red 2 (right reason), fix cycles 0, about 30 min |
| 2026-12-02 | PA2 | W3 #270 merged: author on your messages, ThreadOrigin/ThreadChild/MessageAuthor in openapi.yaml, SDK regenerated (R112, R114 met). Phase verified: green 6/6 (+ regression), red 0, fix cycles 0, phase wall time about 3 h |
