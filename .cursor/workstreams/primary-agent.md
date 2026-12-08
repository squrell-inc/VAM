# Workstream: Primary agent, Part 1 (My assistant)

```yaml
status: active
slug: primary-agent
current_phase: PA3
branch: feat/primary-agent
design_docs:
  - design/primary-agent.md            # PR #261, not yet on the lane branch
specs:
  - spec/features/primary-agent/1-primary-setting.md   # PA1, approved 2026-12-02 (PR #263)
  - spec/features/primary-agent/2-thread-tree-fields.md # PA2, approved 2026-12-02 (PR #262)
  - spec/features/primary-agent/3-delegation.md         # PA3, approved 2026-12-02 (PR #274)
  - spec/features/primary-agent/4-my-assistant-app.md  # PA4, approved 2026-12-02 (PR #283); code in Squrell-App, lane feat/primary-agent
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
| PA3 | Delegation: `delegate_run`, child runs, loop guard, limit, report back, `vam.delegation` card, receipts | L | PA2; fix-card lane on `main` | verified 2026-12-03 (VAM #282-#293, close PR) |
| PA4 | Squrell App, My assistant: settings, open on the assistant, badge, "Started from here", author labels, stale banner | M | group 1: PA1, PA2; group 2: PA3 JSON on the lane | verified 2026-12-02 (Squrell-App #49-#57) |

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

### Phase PA3 — Delegation and report back

**Goal:** the assistant hands a job to another agent the person may use, after the person allows
it on the existing approval card; the job runs as that person in the other agent's Space, in a new
thread linked back, and its result comes back into the asking thread exactly once, labelled as the
other agent's words. Loop guard widened, per-task limit, 24-hour queue limit, `vam.delegation`
card, receipt fields.  
**Depends on:** PA2 (done); the fix-card lane on `main` (merged into the lane at e2527c7).  
**Spec:** `spec/features/primary-agent/3-delegation.md` (approved 2026-12-02, PR #274, PA-R201 to R232,
owner decisions 1 to 15).  
**Plan:** approved 2026-12-02 by Roshan ("approved and merge"), all open-question defaults accepted.  
**Exit:** the eleven scenarios below `active` and green in CI; the thirteen spec-named unit tests
green; every PA-R2xx `Status: met`; the regression set green; `npm run check:gen` green (R232).

#### Code map (verified on `pa3-tracker` at e2527c7, main merged)

Spec line numbers hold on this tree except where a new number is given.

- Run source: `RunSource {Person, Trigger}` and `record()` (`api/run_start.rs:18-49`, `broker:<id>`
  or NULL); stored inside queued rows (`QueuedStart`), so a new variant is additive. Readers:
  `run_source` (`grants.rs:189-209`), `run_task_source` (`grants.rs:151`, person / schedule only;
  test at `:924` uses `broker:vam.delegate`). `GET /v1/runs` `source` comes from `run_source_of`
  (`api/mod.rs:2871-2887`, `trigger` or `person` only; no proto change in PA3, see question 7).
- Loop guard: `check_call` (`grants.rs:236-262`), only for tools in the manifest's
  `run_request_permission.loop_guarded_tools`, refuses only `broker:` (`:249`);
  `LOOP_GUARD_MESSAGE` (`:37-38`); shared App refusal `app_run` (`:265-279`); `refuse()` (`:132`).
- Reserved constants: `DELEGATE_RUN_SOURCE`, `REPORT_RUN_SOURCE_PREFIX` (`notifications.rs:21-28`),
  used only by `run_finished_wanted` (`:1117-1146`, match at `:1124`) and its test (`:2265-2266`).
  Reserved kinds `ReportArrived`, `DelegationStopped`, `DelegationExpired` (`:54-56`) stay without a producer.
- Tool offer pattern: guest spec `notifications_list_tool_spec` (`vam-runtime/src/skills.rs:529`,
  pushed at `:611`, the host's advertised list decides); host catalog entry and opt-in
  `notifications_tool.rs:21-54` (`explicit_allow` is allow-only; delegate takes allow **or** ask,
  decision 3); offered at `manager.rs:1389-1392`; permission classification
  `session_targets.rs:178-194`: a `command: "host"` entry with no skill gets **no** target unless
  it is in `PLAYBOOK_CONTROL_TOOLS` (`:33`) or `command: "builtin"`, so `delegate_run` must be
  classified as `builtin:delegate_run` explicitly; opt-in deny pattern `:283-292`. Internal
  adapters (no approval) `effect_path.rs:62-71`: `delegate_run` must **not** join that list.
- Host tool dispatch: `handle_execute_host_tool` (`host_tools.rs:597`), `notifications_list`
  branch `:854-880`; `cap_output_noted` (`:240`). Agent-list run input pattern:
  `ATTACHED_PLAYBOOKS_FIELD` (`playbook_activation.rs:21`); outbox event pattern
  `append_outbox_event(run_id, EVENT_PLAYBOOK_ACTIVATED, …)` (`playbook_activation.rs:386`).
- Agent access: `agent_access_on` (`agent_access.rs:250`, Usable for a URN with no policy row, so
  existence first), `refusal` (`:280-291`), `require_usable`; `get_agent_record_visible`
  (`catalog.rs`, equal hidden/missing text). Start-time check of a queued start
  `api/inbox.rs:614-620`.
- Spaces and threads: `default_space` (`spaces.rs:449`, creates on first use), `get_space`
  (`:422`), `create_thread` (`:634-650`, writes `origin_kind`), `created_via` CHECK
  `('run','grant','api')` (`:270`), PA2 columns `origin_space_id`, `origin_thread_id`,
  `origin_run_id`, `started_by_agent_urn` already exist (`:215`), `space_for_route` (`:886`).
  **No Space delete route or store function exists** (`api/spaces.rs:23-28`), so "Space gone"
  (R217, R230) is unit-test only.
- Reads: Space entries `origin: {kind}` (`api/spaces.rs:132`); thread read `origin`
  (`api/threads.rs:517-518`, `thread_origin_json` `:547-560`), `children: []` (`:524-525`);
  `you_author()` (`:187-190`, used at `:214`, `:250`, `:274`).
- `task_start`: `record_task_start(…, source)` (`thread_recorder.rs:710`, insert `:741-743`);
  callers `api/mod.rs:3153`, `api/mod.rs:4744`, `api/resume_run.rs:486`.
- Queue: admit (`api/inbox.rs:416`, triggered/queue branch `:490-498`); starter
  `run_queue_pass` (`api/queue.rs:44`), window expiry `:59-65` with `past_its_window` (`:210`,
  reads `caller.not_after`) and `expire()` (`:227`, run ends EXPIRED); `fail()` (`:236`, FAILED);
  caller re-check `QueuedStart::to_caller` (`inbox.rs:152-192`). Stop: queued-run discard
  `api/stop.rs:141-153`, `discard_for_stop` (`:160`, `inbox.rs:269-283`).
- Cards: `append_card_event` (`outbox.rs:438`), `card_id` lift (`:566-568`); built-ins
  `vam-spec/src/jig.rs:29-35`, `FILES: [_; 11]` (`:38-46`) and the registry list (`:214`) must both
  gain the file (the catalog digest changes); `SHOW_JIGS` (`vam-spec/src/outbox.rs:62`).
- Receipts: `requestTrigger` (`receipt.rs:906-917`); `issue_receipt` (`:1140`),
  `issue_missing_receipts` (`:1193`), 60 s no-keys grace (`:1216`); called at start
  (`bin/vamd.rs:638`) and by the 5 s sweeper (`:1015-1027`).
- OpenAPI: `ThreadOrigin` / `ThreadChild` / `MessageAuthor` at `docs/api/openapi.yaml:5686-5720`,
  thread-read `children` `:3981-3985`, messages `task_start` text `:4015-4023`, `author` `:4119`
  (the spec's `:3921-3926` is pre-PA2-W3). SDK: `cd sdk/typescript && npm run gen`.
- New store: `delegations` table (design §3) in a new `delegation.rs` (the spec's unit tests live in
  `vam-orchestrator::delegation`), own `CREATE TABLE IF NOT EXISTS` as `change_proposal.rs:23`.
- e2e harness today (`crates/vam-e2e`): mock tool calls of any offered tool, `approve`/`deny`
  (latest run's approvals, `engine.rs:1702`), `stop`, `send {mode: queue}`, `chat {wait: false}`,
  `restart-vamd`, `expect: {receipt, thread, thread-records, thread-info, event}`, `identity-request`
  with `remember`. **Missing:** (a) following a run vamd starts on its own (only
  `wait-scheduled-run`, filtered to `source.kind: trigger`, `schedule.rs:208-288`; a child or report
  run reads `source.kind: person`); (b) reading a run other than the latest
  (`thread-info`, `thread-records`, `receipt`, `event` all read the latest run); (c) a target URN
  inside a mock tool call: mock scripts load at vamd start without the run tag, chat text expands
  only `{{schedule-id}}` (`engine.rs:1598-1605`), and `{{last:<prefix>}}` splits words on
  `:`/`.`/`/` (`vam-inference/src/mock_script.rs:799-813`), so it cannot return a URN. All three
  land in W0 (PA-3.0).

#### Scenario delta (design/scenarios.md §9)

All new, layer `process`, `needs: process`, ids verbatim from the spec. Eleven is above the
playbook's 3 to 8; the spec lists all eleven and each proves a different requirement, so all are
kept. Identity is `org-member` (as `member`) throughout, so hidden means hidden; `org-admin` (as
`admin`) only where access is changed. New world pieces (W0): `agent-that-delegates`
(`builtin:delegate_run: ask`, `builtin:run: allow`) and `agent-that-delegates-without-asking`
(`builtin:delegate_run: allow`); targets reuse `agent-plain`, `agent-plain-second`,
`agent-with-builtins`, `agent-with-guarded-tool`, `agent-with-shell`,
`agent-with-shell-and-no-internet`.

| # | Scenario | Change | Proves | Given | Why |
|---|---|---|---|---|---|
| D1 | `the-assistant-hands-work-to-another-agent-and-reports-back` | new | PA-R201, R202, R210, R211, R212, R213, R220, R221, R223, R224, R226, R227, R231 | member, `agent-that-delegates`, `agent-plain` | card shows agent, title, exact message; allow; tool answers `started`; child thread `origin.kind: sub_agent` with `from*`, `startedBy`, `task_start` `source.kind: delegate`; parent `children.0.state: done`; `outbox.card` `vam.delegation` ends `done`, `card_id` the child run id; report run `task_start` `source.kind: report`, user message holds `<vam:report`, `author.kind: your_agent`; three receipts carry `delegations`, `requestDelegate`, `requestReports` |
| D2 | `a-denied-delegation-starts-nothing` | new | PA-R203 | member, `agent-that-delegates`, `agent-plain` | deny; `children: []`; no Space or thread for `agent-plain`; no run of it |
| D3 | `a-delegated-agent-cannot-delegate-again` | new | PA-R204 | member, `agent-that-delegates`, `agent-that-delegates-without-asking` (target) | the child calls `delegate_run`; tool result in the child thread holds `delegate_not_from_person` |
| D4 | `an-assistant-cannot-delegate-to-itself` | new | PA-R203, R205 | member, `agent-that-delegates` | own URN; `delegate_self`; `children: []` |
| D5 | `a-delegation-to-an-agent-the-member-may-not-use-is-refused` | new | PA-R206, R207 | admin, member, `agent-that-delegates`, `agent-plain` (restricted: hidden), `agent-plain-second` (`org`, `approval`) | hidden and a missing URN both answer the missing-agent text; visible gets `agent_access_required`; `children: []` |
| D6 | `a-fifth-delegation-in-one-task-is-refused` | new | PA-R208 | member, `agent-that-delegates-without-asking`, four targets (`agent-plain`, `agent-plain-second`, `agent-with-builtins`, `agent-with-shell`) | five calls in one task; four rows in `children`, the fifth result holds `delegate_limit` |
| D7 | `a-delegated-agent-asks-the-member-in-its-own-thread` | new | PA-R214 | member, `agent-that-delegates`, `agent-with-guarded-tool` | follow the child; its `write_file` approval is pending on the child run; parent `children.0.state: waiting`; approve; `done` |
| D8 | `a-delegation-to-a-busy-space-waits-its-turn` | new | PA-R215, R221 | member, `agent-that-delegates`, `agent-with-shell` | member's slow chat holds `agent-with-shell`'s default Space; tool answers `queued`; `children.0.state: queued`; no steer into the live task; child runs after it, `done` |
| D9 | `a-queued-delegation-whose-access-is-removed-reports-not-started` | new | PA-R217 | admin, member, `agent-that-delegates`, `agent-with-shell` | as D8, then admin restricts `agent-with-shell` before the live task ends; child never starts; `children.0.state: not_started`; one report with `outcome="not_started"` |
| D10 | `waiting-reports-survive-a-stop-and-arrive-as-one-task` | new | PA-R228, R229 | member, `agent-that-delegates`, `agent-with-shell`, `agent-with-shell-and-no-internet` | two slow children; member's slow chat holds the parent Space; both children end; member stops the live run; one report run whose user message holds two fences |
| D11 | `a-delegation-continues-an-earlier-child-thread` | new | PA-R210 | member, `agent-that-delegates`, `agent-plain` | first delegation ends; a second chat passes `threadId` (`{{last:th_}}`); the child runs in that thread; the target Space still lists one thread |

Unit-test proven, no scenario (spec Proves lines): PA-R209, R216, R218 (plus
`scheduled-message-runs-at-its-time`), R219, R222, R225, R230; R232 has no CI check
(`npm run check:gen` only). Parts the harness cannot reach and that stay unit tests: the second
clause of R205 (the child would run in the asking Space), "Space gone" in R217 and R230 (no
delete route), byte-for-byte equality of the hidden and missing texts in R206 (D5 asserts the same
fixed text in both), the 24-hour expiry (R216), restart reporting (R225).

Authoring notes for W0: each child's `message` (mock args) carries `e2e-step:<label>
mock-script:<scenario id>` literally, as `trigger-on-a-busy-workspace-runs-after-the-task` does;
report turns match `contains: "<vam:report"` on the last message (the parent thread's history
already carries the script marker); target URNs come from chat text (`{{name:<piece>}}`) through
`urn:vam:agent:local.vam.dev/e2e/{{last:<piece>-…}}`, choosing piece names that are not
prefixes of each other; D6 chains its five calls by `contains` on the previous result's agent name
(the mock is stateless); D10's children sleep so the parent's slow task is live when they end.

**Must stay green** (regression set, all exist in `e2e/scenarios/`): loop guard
`scheduled-message-runs-at-its-time`, `triggered-run-cannot-arm-another-trigger`,
`schedule-is-saved-only-after-the-user-approves`; approvals `approval-suspends-and-resumes`,
`stop-denies-a-pending-approval`, `receipt-names-who-decided-and-from-where`; queue and stop
`queued-message-runs-after-the-task`, `trigger-on-a-busy-workspace-runs-after-the-task`,
`schedule-set-to-skip-does-not-wait-for-a-busy-workspace`, `stop-ends-a-running-task-cleanly`,
`follow-up-continues-after-stop`, `a-revoked-member-cannot-start-a-scheduled-run`;
notifications `background-run-end-notifies-and-chat-turn-does-not`; access
`a-hidden-agent-answers-like-a-missing-one-on-every-catalog-route`,
`an-app-run-is-refused-after-the-owners-access-is-revoked`; cards `long-task-posts-progress`,
`member-asks-an-org-admin-from-the-fix-card`; thread fields (PA2) `a-person-thread-reads-as-person-origin`,
`a-continued-thread-keeps-its-origin`, `a-person-task-start-names-the-person-source`,
`a-scheduled-task-start-names-the-schedule-source`, `a-persons-message-reads-as-theirs`;
receipts and restart `receipt-verifies-offline-and-fails-on-tamper`, `old-receipt-still-verifies`,
`trigger-starts-a-run-as-the-grant-owner`, `follow-up-continues-after-vamd-restart`.

#### Items

- [x] **PA-3.0** (W0, harness and scenarios; no requirement flips): D1 to D11 as `status: pending`
  with `expectFail: { step, class: product }`; world pieces `agent-that-delegates.yaml`,
  `agent-that-delegates-without-asking.yaml`. Runner (`vam-e2e`: `scenario.rs`, `engine.rs`,
  `check.rs`, README lines): (a) `wait-run: { agent, within, label }` follows the first run of that
  agent piece the scenario has not seen (a child, or a report on the assistant) and makes it the
  latest run, as the identity of the run before it; (b) a run selector on `thread-info`,
  `thread-records`, `receipt` and `event` expects (`of: <index>` from 0 in the order the scenario
  saw its runs, or a name a `chat`/`wait-run` step kept with `as:`; W0 picks one form) so a scenario
  can read the asking thread after following a child; (c) `chat` text expands `{{name:<piece>}}`
  and `{{urn:<piece>}}` as `cli` does. No vam-inference change unless question 2's fallback is
  taken. Red for the right reason (`scripts/e2e/run.sh --scenarios <D1..D11>`, class `product`):
  each fails at its first `delegate_run` check (`expect: { approval: pending, tool: delegate_run }`,
  or for D6, whose assistant is allowed, the first tool result naming `delegate_run`), since the tool
  is not offered and the mock call fails as "a tool the request does not offer". Any earlier failure (arrange, harness,
  `check`) is wrong. Check also: `cargo test -p vam-e2e`, `cargo run -p vam-e2e -- check`.
- [x] **PA-3.1** (W1; PA-R218, R219): `RunSource` gains `Delegate {parent_run_id}` and
  `Report {child_run_id}` (or equivalent), `record()` writes `delegate:<parentRunId>` /
  `report:<childRunId>` (decision 1); `DELEGATE_RUN_SOURCE` is dropped and `run_finished_wanted`
  leaves out the `delegate:` prefix and `report:` (decision 12); the loop guard refuses any non-NULL
  `runs.source` (`grants.rs:249`, decision 2), message unchanged. Unit tests:
  `vam-orchestrator::grants::loop_guard_refuses_delegate_and_report_runs`,
  `vam-orchestrator::delegation::run_source_of_child_and_report`; notifications tests move to the
  new prefix.
- [x] **PA-3.2** (W1; R208's limit setting, shared with PA-3.4; the store PA-3.5 and PA-3.8 write): `delegations` table (`child_run_id` key,
  `parent_run_id`, `parent_space_id`, `parent_thread_id`, `owner_user_id`, `agent_urn`,
  `request_digest` = sha256 of `message`, `state`, `reported_at`, `created_at`, plus the asked
  `title` and the host reason, needed by R226 and decision 15) in new `delegation.rs`; insert, state
  update, count per `parent_run_id`, list per parent thread; `VAMD_MAX_DELEGATIONS_PER_TASK` read
  once at start, 0 / negative / non-numeric read as 4 with a warning (decision 6). Unit test
  `vam-orchestrator::delegation::limit_reads_the_env_override`.
- [x] **PA-3.3** (W1; PA-R201, R202): guest `delegate_run_tool_spec` beside
  `notifications_list_tool_spec` (`skills.rs:529`, pushed with it; `agentUrn` required with the
  host-filled enum, `title` 1 to 80, `message` up to 32 KiB, `threadId` optional); host catalog entry
  `side_effect: MutableExternal`, classified as `builtin:delegate_run` (`session_targets.rs:188`),
  offered only when a rule names exactly `builtin:delegate_run` with allow or ask, whatever the run
  source (decision 3; `manager.rs:1389` and `session_targets.rs:283` patterns); not an internal
  adapter, so `ask` raises the existing approval card with agent, title and exact message. Agent
  list: a host-written run input (as `attached_playbooks`), up to 20 agents the person may use, most
  recently used first, the run's own left out. Until PA-3.4, the host branch answers a typed
  "not available yet" error after Allow, so nothing starts. Unit test
  `vam-orchestrator::delegation::agent_list_leaves_out_the_caller_and_stops_at_max_agents`. Turns green D2.
- [x] **PA-3.4** (W2; PA-R203 to R209, decision 13): the host branch of `delegate_run` in
  `host_tools.rs` calling `delegation.rs`; after Allow, read from the leased run, never the args:
  `runs.source` not NULL → `delegate_not_from_person:` (R204), a shared App run → the same code
  (decision 13); `title`/`message` shape → typed error (R209); own agent, or a child that would run
  in the asking Space → `delegate_self:` (R205); missing or hidden agent → the missing-agent text
  through the same constructor (R206); visible not usable → `agent_access_required:` (R207);
  `threadId` not an earlier child thread of `agentUrn` owned by the person → the missing-thread text
  (R209, decision 5); rows for the run at the limit → `delegate_limit:` (R208). Every refusal writes
  no thread, run, row, card or report (R203). Unit tests
  `vam-orchestrator::delegation::refused_in_schedule_and_report_runs`,
  `vam-orchestrator::delegation::arguments_are_checked`, plus one per refusal and hidden-equals-missing
  text. Turns green D4, D5.
- [x] **PA-3.5** (W3; PA-R210, R211, R212, R213, R214, R220 delegate part, decision 14): on a pass,
  resolve the Space (target's default Space for the person, `released`, `draft` only when the person
  sees only their own draft; or the named thread's Space), make the child thread
  (`create_thread` with `created_via` from today's set, `origin_kind = sub_agent`, the asking run's
  Space, thread and run ids, `started_by_agent_urn`), record the `delegations` row and the child run
  in one store step **before** the tool answers, then start the run through `start_run` with a copy
  of the asking run's caller and `RunSource::Delegate` (target's own spec, policies, model, budget;
  nothing carried from the assistant; its approvals land on the child run, R214). W2 notes for W3:
  `delegation::check()` returns `Checked` (owner, asking run, Space, thread, target, named child
  thread) and reads only; it passes `org_admin = false` because the leased run has no `users:admin`
  flag (TODO(PA-3.5) in `delegation.rs`), so `start_run` re-checks access with the real caller copied
  from the asking run; and the limit check (R208) and the `delegations` insert race, so re-count
  `count_delegations_for_run` inside the insert transaction and refuse `delegate_limit:` there too.
  Tool answer
  `{childRunId, agent {urn, label}, spaceId, threadId, state: started, note}`; a busy Space is
  PA-3.7. Reads: Space entries and thread read add `fromSpaceId`, `fromThreadId`, `fromRunId`,
  `startedBy {agentUrn, label}` for `sub_agent` rows (R212); `run_task_source` returns
  `{kind: delegate, parentRunId, byAgent}` (R220). Turns green D3 (D11 moved to W6: its when.6 waits for the report run).
  W3 left these held for later waves: R210 (gap: decision 7, the child's first-message author
  `your_agent`, is planned for W6), R213 (queued answer, W5), R214 (D7, which W4 turned green) and R220 (the
  report part, W6). Their Status stays `pending` until then; W4 flipped R214.
- [x] **PA-3.6** (W4; PA-R221, R222, R223): `children` on the thread read from the thread's
  `delegations` rows, oldest first, `{spaceId, threadId, label, agentUrn, agentLabel, state}`,
  `waiting` derived from a pending approval or gate on the child run; `spec/jig/builtins/delegation.json`
  (`vam.delegation`, data agent, title, state, spaceId, threadId, `card_id`; closed-catalog
  primitives, no action, empty result) registered in `jig.rs` (`FILES` and the registry list), kept
  out of `SHOW_JIGS` (decision 10); emitted as `outbox.card` `source: host` on the asking run with
  `card_id` = child run id at start and at every child state change (start, park, resume, end,
  not started), also after the asking run ended, outside the guest rate. Unit test
  `vam-spec::jig::delegation_builtin_is_display_only`. Turns green D6, D7.
  Built (W4): `children[].label` is the child thread's label; `waiting` = child run PAUSED or an
  undecided approval (`pending_approval_kind` alone, the only signal the store has); state hooks in
  `update_run_state`, `complete_run_with_result_now`, `claim_parked_run` write `done`/`failed` and
  emit the card; `delegation::run` answers a replay (same run and call id) before any check; an
  empty `call_id` is refused `delegate_call_id_missing:` (fail closed). D1, D8, D9, D10 still red:
  stale mock rules fixed, expectFail moved only.
- [x] **PA-3.7** (W5; PA-R215, R216, R217): a busy target Space queues the child as a whole run
  (the triggered-fire branch of `admit`, never steer) with `caller.not_after` = queued time + 24 h;
  the tool answers `state: queued`; the starter starts it when the Space frees; past the window, or
  at start with the Space gone, the agent no longer usable (`api/inbox.rs:614`), or the stored caller
  refused by `to_caller` (revoked key, deactivated user) → never started, delegation `not_started`
  with a host reason (expired, no access, Space gone), the card updated. Unit test
  `vam-orchestrator::delegation::queued_child_expires_after_24h`, plus Space-gone and revoked-key
  tests. Turns green D8.
  Built (W5): `record_child` reads the target Space's holding run (`api::inbox::holding_run_on`,
  store only) just before its transaction; busy → in the same transaction a `run_inbox` QUEUE row
  behind the live run whose `started_run_id` is the child's own PENDING run (no second run), the
  whole child spec and the caller copy with `not_after` = queued time + 24 h; row `queued`, answer
  `queued`. A task that ends in between leaves the child behind an ended run (next pass starts it);
  one that takes the Space after a `started` answer makes the start answer Busy and
  `queue_after_busy_start` queues it then (window from then, card `queued`). `api/queue.rs` splits
  `prepare_queued` (checks) from the start; a delegated child adds `recheck_queued_child` (Space
  gone, agent no longer usable with the re-checked caller) after `to_caller`; `expire()`/`fail()`
  call `delegation::never_started` (row `not_started`, reasons `expired`, `no access`, `Space gone`,
  `start failed`, `stopped`; run EXPIRED/FAILED/CANCELLED). The adoption in
  `persist_run_spec_with_origin` moves `queued` to `running` before the `running` card (W4 follow-up
  2); a replay answers the stored first answer, new additive column `delegations.answer_state`
  (follow-up 1); `children_json` keeps a row whose place is unreadable, empty ids, title as label
  (follow-up 3). A stop or cancel of the run a child waits behind keeps the child (R215: a stop frees
  the Space), so `discard_run_inbox` skips QUEUE rows whose run has a `delegate:` source; a stop of
  the queued child itself reads `not_started` (`stopped`). R217 stays `pending` until D9 (W6).
- [x] **PA-3.8** (W6; PA-R224, R225, R226, R227, R230, R220 report part, decision 7):
  on a child's end in any state or `not_started`, in one store step set `reported_at` and queue one
  report task on the parent thread (same person, parent Space's agent, `RunSource::Report`); the
  sweeper does the same for ended or `not_started` rows with no `reported_at` at start
  (`bin/vamd.rs:638`) and on each receipt sweep (`:1023`); wait up to 60 s for the child receipt,
  then report without a digest. Report user message `<vam:report agent outcome run receipt>` with
  the asked title, approval counts, final reply capped at 8 KiB by `cap_output_noted`, labelled
  "not checked by VAM", fence text inside neutralised; `task_start` `{kind: report, childRunId,
  agentUrn, outcome, receiptDigest}`; `author: {kind: your_agent, agentUrn, label}` on that message
  in both views, and on the child thread's first message naming the assistant (decision 7); an
  undeliverable report (parent Space gone, assistant not usable) starts nothing, sets `reported_at`
  and appends `vam.v1.delegation.report_undelivered` (host ids only) on the child run. Unit tests
  `vam-orchestrator::delegation::failed_child_reports_failed`,
  `…::sweeper_reports_after_restart_once`, `…::report_is_fenced_and_capped`,
  `…::undelivered_report_is_an_outbox_event`, `…::child_runs_and_reports_after_the_asking_run_dies`.
  Turns green D9.
  Built (W6): `delegation/report.rs`. `queue_report_if_due` is due when the row ended and the child
  has a receipt or ended 60 s ago (no sleep, a condition each sweep reads); one transaction sets
  `reported_at` conditionally and inserts the PENDING report run (`report:<child>`, the parent
  Space's agent, the parent run's `agent_ref`, the delegation's caller copy with source `Report`);
  callers: the end writes, `issue_receipt`, `never_started`/`child_not_started` (which issue the
  never-run child's receipt at once), and `queue_due_reports` at vamd start and on each receipt
  sweep (it first settles rows whose run ended without the row following). Busy parent Space: a
  whole-run QUEUE row, no window; `start_reports` in the queue pass. Undelivered (Space gone,
  assistant not usable, caller refused) at queue time or at start: no run / run FAILED, outbox
  `vam.v1.delegation.report_undelivered` on the child run. Fence attributes are host values,
  escaped; `<` before `vam` (any case, spaces, slash, invisible characters, look-alike brackets)
  becomes `&lt;` in title and reply, then the reply is capped. Authors: `agent_authors` relabels the
  first main-lane user message of a `report:` run (child agent) or a `delegate:` run (assistant) in
  both message views. New additive columns `delegations.report_run_id`, `report_digest`. The
  delegated default Space is now named by the agent's name (URN last segment), as D11 then.1 reads.
  W5 follow-ups: a store error on `recheck_queued_child`'s lookup refuses (start failed); a full
  queue at a Busy start records `not_started`. D11 green. D9 and D1 held at a `then` the product
  cannot meet (owner decision needed, no `then` edited): D9 then.6 counts 1 run of the target, but
  the never-started child is a recorded run (R213, open question 6), so 2 are listed; D1 then.5
  requires every `task_start` on the report's thread to be `report`, but the report runs on the
  asking thread (R224), which also holds the person's task starts. Both `expectFail` sit there.
- [x] **PA-3.9** (W7; PA-R228, R229): a report for a busy parent Space queues, never steers; the
  starter joins every report waiting on one thread into one task (one message, one fence per child in
  end order; both sources name the oldest child; `author` names the agent if one, else lists them
  with no `agentUrn`; decision 8); a stop in the parent Space keeps queued report tasks while it
  discards the person's queued messages (`api/stop.rs:141-160`). Unit tests for the join shape and
  for stop keeping reports. Turns green D10.
  W7 notes (from W6): a report for a busy parent Space is already queued as a whole run, never a
  steer (`delegation/report.rs` `queue_report_if_due`, `queue_report_after_busy_start`, both marked
  `W7 (PA-R228)` where the join goes). A stop still discards a queued report task with the person's
  queued messages (`inbox_store.rs` `discard_run_inbox`, marked `W7 (PA-R229)`), and since
  `reported_at` is already set that report never arrives: W7 keeps it, as delegated children are kept.
  W7 built: the join happens while the report waits, at enqueue (owner, 2026-12-02), equivalent to
  decision 8: in `queue_report_if_due`'s transaction, after the conditional `reported_at` write, a
  report for a thread that already holds a waiting report run (same Space, parent thread, person,
  agent; PENDING, no session, source `report:%`, not starting now) appends its fence to that run's
  stored request, its queue row text and queued request, and points `report_run_id` at it; else it
  inserts a run as in W6. No run is created and then deleted, so no `run.created` outbox row is
  orphaned. `runs.source` keeps the oldest child; the starter marks the start, then refreshes the
  message from the store, so a join cannot be lost to a start already reading. Mixed agents read
  `author {kind: your_agent, label: "A, B"}` with no `agentUrn`. Held: a stop aimed at one queued
  report run (not the live task) still discards it (`api/stop.rs` queued path), unchanged.
- [x] **PA-3.10** (W8; PA-R231, R232): receipt host-tier fields beside `requestTrigger`: the asking
  run's `delegations [{childRunId, agentUrn, threadId, state, requestDigest}]`, the child's
  `requestDelegate {parentRunId, agentUrn}`, the report's `requestReports [{childRunId,
  receiptDigest}]` (decision 9; digests only). `docs/api/openapi.yaml`: filled `children`,
  `author.kind: your_agent` with `agentUrn`, `task_start` source kinds `delegate` and `report`;
  `npm run gen`, commit `openapi.d.ts`, `npm run check:gen && npm run typecheck`. Docs:
  `runtime/tools.md` (the tool), `security/run-receipt.md` (the fields),
  `storage/turn-commits.md:112` (source kinds). Unit tests for each receipt field. Turns green D1.

Each wave PR sets its items' requirements to `Status: met` in the spec and flips its scenarios to
`active`.

#### Waves

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PA-3.0 | none (D1..D11 red, right reason) | none | vam | Sonnet low | 90 min | approval | `CI: scenarios=the-assistant-hands-work-to-another-agent-and-reports-back,a-denied-delegation-starts-nothing,a-delegated-agent-cannot-delegate-again,an-assistant-cannot-delegate-to-itself,a-delegation-to-an-agent-the-member-may-not-use-is-refused,a-fifth-delegation-in-one-task-is-refused,a-delegated-agent-asks-the-member-in-its-own-thread,a-delegation-to-a-busy-space-waits-its-turn,a-queued-delegation-whose-access-is-removed-reports-not-started,waiting-reports-survive-a-stop-and-arrive-as-one-task,a-delegation-continues-an-earlier-child-thread,scheduled-message-runs-at-its-time,approval-suspends-and-resumes` | [x] | W0 PR |
| 1 | PA-3.1, 3.2, 3.3 | D2 | PA-R201, R202, R218, R219 (R208 env read, shared with W2) | vam | Opus high (loop guard and a new tool's permission classification: authorization) | 120 min | 0 | `CI: scenarios=a-denied-delegation-starts-nothing,scheduled-message-runs-at-its-time,triggered-run-cannot-arm-another-trigger,schedule-is-saved-only-after-the-user-approves,background-run-end-notifies-and-chat-turn-does-not,approval-suspends-and-resumes,a-person-task-start-names-the-person-source,a-scheduled-task-start-names-the-schedule-source lane=yes` | [x] | W1 PR |
| 2 | PA-3.4 | D4, D5 | PA-R203 to R209 | vam | Sonnet high (owner, 2026-12-02) | 90 min | 1 | `CI: scenarios=an-assistant-cannot-delegate-to-itself,a-delegation-to-an-agent-the-member-may-not-use-is-refused,a-denied-delegation-starts-nothing,a-hidden-agent-answers-like-a-missing-one-on-every-catalog-route,an-app-run-is-refused-after-the-owners-access-is-revoked,approval-suspends-and-resumes,stop-denies-a-pending-approval` | [x] | W2 PR |
| 3 | PA-3.5 | D3 (D11 moved to W6: its when.6 waits for the report run) | PA-R210 to R214, R220 (delegate) | vam | Opus high (runs as the person from a copied caller; row recorded before the answer) | 120 min | 2 | `CI: scenarios=a-delegated-agent-cannot-delegate-again,a-delegation-continues-an-earlier-child-thread,a-denied-delegation-starts-nothing,an-assistant-cannot-delegate-to-itself,a-delegation-to-an-agent-the-member-may-not-use-is-refused,a-person-thread-reads-as-person-origin,a-continued-thread-keeps-its-origin,a-person-task-start-names-the-person-source,the-node-default-assistant-applies-until-a-member-picks-their-own,approval-suspends-and-resumes` | [x] | W3 PR |
| 4 | PA-3.6 | D6, D7 | PA-R221, R222, R223 | vam | Sonnet medium (one read, one display-only card; vam-spec forces the workspace) | 90 min | 3 | `CI: scenarios=a-fifth-delegation-in-one-task-is-refused,a-delegated-agent-asks-the-member-in-its-own-thread,a-delegated-agent-cannot-delegate-again,a-delegation-continues-an-earlier-child-thread,long-task-posts-progress,member-asks-an-org-admin-from-the-fix-card,a-person-thread-reads-as-person-origin tests=workspace` | [x] | W4 PR |
| 5 | PA-3.7 | D8 | PA-R215, R216, R217 | vam | Opus high (queue, 24 h window, start-time re-check: concurrency and authorization) | 120 min | 4 | `CI: scenarios=a-delegation-to-a-busy-space-waits-its-turn,a-delegated-agent-asks-the-member-in-its-own-thread,queued-message-runs-after-the-task,trigger-on-a-busy-workspace-runs-after-the-task,schedule-set-to-skip-does-not-wait-for-a-busy-workspace,a-revoked-member-cannot-start-a-scheduled-run,stop-ends-a-running-task-cleanly` | [x] | W5 PR |
| 6 | PA-3.8 | D9, D11 | PA-R220 (report), R224, R225, R226, R227, R230 | vam | Opus high (exactly-once reporting, sweeper after restart, injected text fence) | 120 min | 5 | `CI: scenarios=a-queued-delegation-whose-access-is-removed-reports-not-started,a-delegation-continues-an-earlier-child-thread,a-delegation-to-a-busy-space-waits-its-turn,a-delegated-agent-asks-the-member-in-its-own-thread,a-persons-message-reads-as-theirs,background-run-end-notifies-and-chat-turn-does-not,follow-up-continues-after-vamd-restart,queued-message-runs-after-the-task` | [x] (D9 held, see PA-3.8) | |
| 7 | PA-3.9 | D10 | PA-R228, R229 | vam | Sonnet high (owner, 2026-12-02) | 90 min | 6 | `CI: scenarios=waiting-reports-survive-a-stop-and-arrive-as-one-task,a-queued-delegation-whose-access-is-removed-reports-not-started,queued-message-runs-after-the-task,stop-ends-a-running-task-cleanly,follow-up-continues-after-stop,stop-denies-a-pending-approval` | [x] | W7 PR |
| 8 | PA-3.10 | D1 | PA-R231, R232 | vam | Sonnet medium (additive receipt fields, OpenAPI and SDK regen, docs) | 90 min | 7 | `CI: scenarios=the-assistant-hands-work-to-another-agent-and-reports-back,a-denied-delegation-starts-nothing,a-delegated-agent-cannot-delegate-again,an-assistant-cannot-delegate-to-itself,a-delegation-to-an-agent-the-member-may-not-use-is-refused,a-fifth-delegation-in-one-task-is-refused,a-delegated-agent-asks-the-member-in-its-own-thread,a-delegation-to-a-busy-space-waits-its-turn,a-queued-delegation-whose-access-is-removed-reports-not-started,waiting-reports-survive-a-stop-and-arrive-as-one-task,a-delegation-continues-an-earlier-child-thread,receipt-verifies-offline-and-fails-on-tamper,old-receipt-still-verifies,trigger-starts-a-run-as-the-grant-owner,receipt-names-who-decided-and-from-where` | [x] | W8 PR |

All PRs share the lane branch, so waves run strictly one after another. W1 carries `lane=yes`
because it changes `vam-runtime` (the guest's tool list). D1 is red until W8 because it asserts
the receipts; each earlier wave's CI keeps the scenarios already green.

#### Open questions (each with a default)

1. **Runner additions in W0** (`wait-run`, a run selector on four expects, `{{name:}}`/`{{urn:}}`
   in chat text). Default: add all three; without them no scenario can follow a child, read the
   asking thread afterwards, or name a target agent from a mock.
2. **Five calls from a stateless mock (D6).** Default: four distinct target agents, each next call
   keyed on `contains` of the previous result's agent name; fallback, if that proves brittle in W0,
   a mock-only rule condition counting earlier calls of a tool (vam-inference `mock_script.rs`).
3. **Order of the checks** when several apply (the spec lists them, the design says after Allow).
   Default: source and shared App, argument shape, self, access (missing/hidden, then visible),
   `threadId`, limit. Each scenario hits only one, so the order is unit-tested.
4. **Delegation state stored vs shown.** Default: the row stores `queued`, `running`, `done`,
   `failed`, `not_started`; `waiting` is derived at read time from a pending approval or gate on the
   child run, so no write on park and resume (the card still updates on both, R223).
5. **The asking run's receipt `delegations[].state`.** A receipt is signed once, when the asking
   run ends, usually before the child does. Default: the state at issue (`started`/`queued` as
   recorded); no re-issue.
6. **How a never-started child run ends.** Default: past the window the run ends `EXPIRED` (as a
   queued fire today, `api/queue.rs:227`); refused at start it ends `FAILED` with the host reason
   (`:236`); in both the delegation reads `not_started` and reports `outcome: not_started`.
7. **`GET /v1/runs` `source` of child and report runs** reads `person` (`api/mod.rs:2871-2887`,
   proto `RunSource` only knows `trigger`); the spec changes no proto and no runs route. Default:
   unchanged in PA3. Showing `delegate`/`report` there **needs Roshan (spec change class B)**.
8. **Child thread's first-message author (decision 7)** is decided but in no requirement's text (the
   change table files it under R210). Default: build it in PA-3.8 beside R227 with a unit test and
   add one clause to R210's text in W6's PR as a class A wording fix; no scenario step added.
9. **Loop guard text.** `LOOP_GUARD_MESSAGE` says "a run a trigger started"; R218 says "the loop
   guard message". Default: keep the constant as it is; rewording it is class A.
10. **Child thread `created_via`.** Default: `'run'` (today's set, `spaces.rs:270`); the origin
    columns, not `created_via`, say it is a sub-agent thread.

**Phase close (2026-12-03):** D1..D11 active and green; PA-R201..R232 all met; spec
`status: verified`. Owner card (2026-12-03) fixed two scenario `then` lines that contradicted the
spec (D9 then.6 child run count, D1 then.5 any-match on the report task_start; runner `thread-records.any`).
Left as follow-ups, non-blocking: a delegation re-check at start covers the oldest joined child's
caller copy only (same owner and agent are enforced at join); `delegations[].state` in receipts uses
the stored state, not the read state (`waiting` is derived).

**Team checklist — Phase PA3** (about 15 minutes; app, CLI or `curl` only)

Setup: deploy vamd from `feat/primary-agent` (the `delegations` table and columns are added on start;
optional `VAMD_MAX_DELEGATIONS_PER_TASK`, default 4). One member; an assistant whose policy names
`builtin:delegate_run`; a second agent the member may use, with a shell tool.

1. Ask the assistant to have the second agent do a small task. An approval card appears for
   `delegate_run`; approve it. The tool answers `started` with a `childRunId`.
2. Read the asking thread: `children[0]` names the second agent with `state` running, then `done`;
   a `vam.delegation` card shows the child's title and state.
3. Open the child's thread (its `threadId`): `origin.kind: sub_agent`, `startedBy` names the
   assistant, and its first message reads `author.kind: your_agent`.
4. When the child ends, one new task runs in the asking thread: its user message is a
   `<vam:report ...>` block, `author.kind: your_agent` naming the second agent; `task_start`
   `detail.source.kind: report`. The assistant replies with the result.
5. Deny a second delegation: nothing starts and no child appears.
6. Ask the second agent itself to delegate: refused (no tool, or "cannot delegate again").
7. Keep the second agent busy in another chat, then delegate to it: the child waits (`waiting`),
   then runs after the busy task ends, and reports once.
8. Repeat 7, but restrict the second agent before the busy task ends: the child never starts,
   `children[0].state` is `not_started`, and one report with `outcome="not_started"` arrives.
9. Fetch the asking run's receipt: `receipt.delegations[0]` has the child id, state and a
   `requestDigest`; the child's receipt has `requestDelegate.parentRunId`; the report run's has
   `requestReports[0].childRunId`. `vam receipt verify` passes on each.

Report: pass, or the step number with the response body or a screenshot.

### Phase PA4 — My assistant in the Squrell App

**Goal:** the app opens on the person's assistant, lets them pick it on the Profile page, warns
with a banner when they are on the default, and shows hand-offs plainly: the "Started by your
assistant" badge, the "Started from here" panel, "From <agent>" bubbles, and the live
`vam.delegation` card. It reads only JSON PA1 to PA3 already serve; no vamd change.  
**Depends on:** group 1 on PA1 and PA2 (done); group 2 on PA3's JSON on the lane (see the waves).  
**Spec:** `spec/features/primary-agent/4-my-assistant-app.md` (approved 2026-12-02, PR #283, PA-R301
to R340, owner decisions 1 to 12, two-group build order).  
**Plan:** approved by Roshan 2026-12-02 (all question defaults).  
**Exit:** the fourteen scenarios in `e2e/my-assistant.spec.ts` green in the Desktop Web project
with no pending marker left; the spec-named unit tests green (vitest in CI, `cargo test` in
`src-tauri` run locally and pasted); every PA-R3xx `Status: met`; `yarn test` and the Desktop Web
project green.

**Repos and lane.** All code is in Squrell-App. Squrell-App gets a lane branch `feat/primary-agent`
cut from `main` (done, 7d49aa7); the PR test workflow (owner decision 11) is Squrell-App #49 into
that lane, before W1 (question 3). Wave PRs target
the Squrell-App lane; the orchestrator merges them. VAM changes only the spec's `Status:` lines and
this tracker, in **two small VAM PRs into `feat/primary-agent`**: one when group 1 is done (W4), one
at phase close (W6). That is the cheapest: each is docs-only (`docs.yml`), and a VAM PR per wave would
add five more runs and reviews for one-line flips. Tracker ticks and progress rows ride in those
two PRs; if the orchestrator must restart mid-group, it opens the tracker PR early.

#### Code map (verified on Squrell-App `origin/main` at 7d49aa7)

Every file:line the spec cites holds on this tree. Extra facts found here, not in the spec:

- Identity: `MeInfo` (`types/vam.ts:23-38`); `normalizeMePayload` (`:308-359`) drops unknown fields
  and treats absent `adminOfAgents` as `[]`, not the fallback (`:337-339`), the model for PA-R302.
  Start-up restore reads `vam_saved_user`, then the live `/v1/me` replaces it (`:405-470`);
  `persistCurrentUser` writes both stores and fires `ME_UPDATED_EVENT` (`:818-833`). Playwright
  against `yarn dev` is not "test" mode (`isAutomatedTestRuntime`, `:755-762`), so the mock's
  `/v1/me` drives the scenarios and the seeded `vam_saved_user` is the restored copy.
- Home: the placeholder redirect is `layouts/AppLayout.tsx:503-553`; the first agent is picked in
  **two** places, `AppLayout.tsx:589-591` and `context/WorkspaceChatContext.tsx:1186-1191`
  (`loadLiveAgents`, `list[0]` when the current id is not listed; initial id `"coding-assistant"`,
  `:282`). The Marketplace "Chat" action opens `/agents/<slug>/workspaces/default/threads/new`
  (`pages/MarketplacePage.tsx:135`): a placeholder Space that names an agent, so PA-R306 applies.
  Routes are a `HashRouter` (`App.tsx:353`): scenarios open `/#/...`, and `/profile#my-assistant`
  must scroll to the section in code (no browser anchor jump).
- Picker: Profile page sections `pages/ProfilePage.tsx:206-268`, Back fallback `:116`. PUT pattern
  with a caller key: `requestAgentAccess` (`services/agentAccess.ts:73-88`, `headers` plus
  `tauriArgs.idempotencyKey`). Refusal classifier `types/agentAccess.ts:222-237` maps **every** 409
  to `conflict` (no `space_agent_mismatch:` check) and a 404 without a VAM body to `route_missing`,
  so PA-R312 adds the marker check and treats both 404 kinds alike. No route opens one agent's
  Marketplace page: `MarketplaceAgentsList` keeps the selection in state and `initialSelectedAgentId`
  (`:46`) is never fed from the URL (question 2).
- Tauri: `MeInfo` `src-tauri/src/vamd.rs:35-58`; `authenticated_put` (`:709`) mints its own
  `Idempotency-Key` (`:717`), so the new command needs an `authenticated_put_with_key` beside
  `authenticated_delete_with_key` (`:680`) and `authenticated_post_with_key` (`:829`). Command
  pattern `put_allowed_models` (`lib.rs:849`), registered in `generate_handler!` (`lib.rs:2444`,
  `:2484`). No capability file lists app commands (`build.rs` is plain). `serve_once` test helper
  `vamd.rs:3189`, pattern test `:3207`.
- Thread read: the app never calls `GET /v1/workspaces/{id}/threads/{thread}` today (only
  `.../messages`, `services/workspaces.ts:998-1020`); a new read goes through the generic `vamd_get`
  command (`lib.rs:389`), so no Tauri change. History loads in `ChatPage.tsx:155-163` through
  `loadThreadHistory` (`WorkspaceChatContext.tsx:1348`), which folds `sender: "agent"` into
  `"assistant"` (`:1355-1358`).
- Author: `ThreadRecord` (`types/vam.ts:1424`) has no `author`; `ThreadChatMessage` (`:1608`) and
  `ChatMessage` (`WorkspaceChatContext.tsx:63`) carry none. User bubbles render through
  `ChatMarkdown` (`components/dashboard/DashboardChatView.tsx:1002-1062`): PA-R319 must bypass it.
- Cards (group 2): built-ins `jig/registry.ts:92-100`; `SPEC_FILES` and pin `jig/specDigest.ts:12-28`
  (test-only, the app never compares digests with vamd); registry test `jig/check.test.ts:57`;
  `cardFrom` accepts only `vam.progress` (`utils/outbox.ts:53-62`); reload filter `toolCardEvents`
  (`utils/chatInbox.ts:210-212`) used by the hydration at `WorkspaceChatContext.tsx:433-449`;
  agent-less route `routes/AppRoutes.tsx:164-167`. VAM `FILES` (`crates/vam-spec/src/jig.rs:38-50`)
  has 11 entries; `spec/jig/builtins/delegation.json` is not on the lane yet (PA-3.6).
- Tests: `yarn test` on 7d49aa7: 139 files, 1456 passed, 2 skipped. Desktop Web on 7d49aa7 (build thread):
  39 passed, 10 failed (need a live node or outside host), 4 skipped. Pending convention
  in this repo (agent access W0, commit bb96315): Playwright `test.fail(!strict, "<reason>")` with a
  strict env switch, vitest `it.fails`, Rust `#[ignore]`. `test.fail` is used, not `test.fixme`:
  it runs the test and goes red if a pending scenario passes early. Waits stay at 5 s
  (`actionTimeout`) so a missing UI fails by assertion, not timeout (a timeout is not an expected
  failure).

#### Scenario delta

All new, Playwright titles in a new `e2e/my-assistant.spec.ts`, Desktop Web project, vamd mocked
by a new stateful `e2e/fixtures/myAssistantMock.ts` in the style of `e2e/fixtures/appsMock.ts`.
The spec lists fourteen titles (twelve for group 1, two for group 2), above the playbook's 3 to 8;
each proves different requirements, so all stay. Requirement ids and plan numbers never appear in
test or fixture files.

| # | Scenario | Group | Proves | Given (mock) |
|---|---|---|---|---|
| M1 | `home-opens-on-the-assistant-space-and-latest-thread` | 1 | PA-R303, R326 | `primaryAgent` `sp_a`, `source: user`, `stale: false`; two agents; `sp_a` with threads |
| M2 | `home-opens-the-assistant-before-its-space-exists` | 1 | PA-R304 | `primaryAgent` without `spaceId`; `POST /v1/runs` body has no Space id |
| M3 | `home-without-an-assistant-opens-the-agent-list-as-today` | 1 | PA-R305, R339 | no `primaryAgent` |
| M4 | `home-falls-back-when-the-assistant-is-not-in-the-agent-list` | 1 | PA-R331 | assistant missing from `GET /v1/agents`; then `GET /v1/agents` 500 |
| M5 | `another-agent-stays-one-tap-away` | 1 | PA-R306, R325 | assistant set; deep link to another agent's thread; third agent picked in the sidebar |
| M6 | `a-member-picks-their-assistant-and-home-follows` | 1 | PA-R307, R308, R309, R311 | `source: node`; agent B with Spaces; PUT answers 200 |
| M7 | `a-member-clears-their-assistant-back-to-the-default` | 1 | PA-R310, R311 | `source: user`; PUT answers the default, then none |
| M8 | `an-assistant-pick-refusal-is-explained` | 1 | PA-R312 | PUT answers 404, 403 marker, 409 marker, 403 no marker, 500 in turn |
| M9 | `a-stale-assistant-shows-the-default-banner` | 1 | PA-R314, R326, R336, R340 | `source: node`, `stale: true`; a pick answers `stale: false` |
| M10 | `a-child-thread-shows-where-it-came-from` | 1 | PA-R315, R316, R330, R338 | thread reads: `sub_agent` with `from*` and `startedBy`; `person`; `schedule` |
| M11 | `started-from-here-lists-the-children-and-opens-one` | 1 | PA-R315, R317, R327, R328, R334 | two children (`running`, `done`); `children: []`; a read that answers 500 |
| M12 | `a-report-shows-as-from-the-other-agent` | 1 | PA-R318, R319, R329 | user records with `your_agent` (label "Cornerstone agent", a markdown link), `you`, and no `author` |
| M13 | `the-delegation-card-shows-and-updates-in-place` | 2 | PA-R321, R323 (reload), R332, R333, R335 | run events: host `vam.delegation` `running` then `done` on one `card_id`, a bad card on another |
| M14 | `a-running-child-refreshes-until-it-ends` | 2 | PA-R337 | one child `running`, next thread read `done`; clock stepped 10 s |

PA-R324 is proven by every scenario: the mock answers 404 to any vamd path outside its allowlist
and each test fails if one was called.

Unit tests (spec Proves lines): `src/types/vam.me.test.ts::keeps primaryAgent from /v1/me and
drops a malformed one` (R301), `::a live /v1/me without primaryAgent clears the saved one` (R302);
`src-tauri/src/vamd.rs::me_info_keeps_primary_agent` and
`::put_my_primary_agent_sends_the_idempotency_key_and_path` (R313, local `cargo test`); group 2:
`src/jig/specDigest.test.ts::matches the digest pinned from vam`, `::holds exactly the files the
digest covers`, `src/jig/check.test.ts::loads the eight built-ins and the 14 primitives` (R320);
`src/utils/outbox.test.ts::paints vam.delegation only from a host card event` (R322),
`::paints nothing for a vam.delegation card whose data fails the check` (R333);
`src/utils/chatInbox.test.ts::keeps host vam.delegation cards from a finished run's events` (R323).

**Must stay green:** all of `yarn test`; Desktop Web `e2e/agent-access.spec.ts` (chat gate,
`/v1/me` fields), `spaces-threads-schedule.spec.ts`, `chat-steer-stop.spec.ts`, `fix-card.spec.ts`,
`notifications.spec.ts`, `apps.spec.ts`, and for group 2 `jig-cards.spec.ts`. Closest unit files:
`layouts/AppLayout.agentSwitch.test.tsx`, `AppLayout.agentsList.test.tsx`, `pages/ChatPage.test.tsx`,
`pages/ProfilePage.test.tsx`, `context/WorkspaceChatContext.test.tsx`, `types/vam.me.test.ts`,
`utils/threadLog.test.ts`, `utils/outbox.test.ts`, `utils/chatInbox.test.ts`, `jig/*.test.ts`.

#### Items

Group 1 (build now):

- [x] **PA-4.0** (W0, scenarios; no requirement flips): `e2e/my-assistant.spec.ts` with M1 to M12,
  each `test.fail(!strict, "not built yet")` under a strict env switch (`MY_ASSISTANT_STRICT=1`), 5 s
  waits, skipped outside the Desktop Web project. `e2e/fixtures/myAssistantMock.ts`
  (`installMyAssistantMock(page, opts)`): seeds the signed-in local storage; state for `me` (optional
  `primaryAgent`), `GET /v1/agents` (or a failure), each agent's Spaces (`GET /v1/spaces?agentUrn=`)
  and Space reads with threads newest first (`GET /v1/spaces/{id}`), thread reads (origin, children,
  or a failure status), messages per thread (records with `author`), a queue of answers for
  `PUT /v1/me/primary-agent`; records `calls`, request bodies and headers; answers the routes the app
  already calls on these screens (allowlist taken from a run on `main`); anything else answers 404 and
  is recorded, and an `afterEach` asserts none were (R324). The two `vam.me.test.ts` tests as
  `it.fails`. The Rust tests are written test-first inside W2 (they cannot compile before the
  command exists). Red for the right reason: with the strict switch each test fails at its first new
  assertion (landing address, "My assistant" section, banner, badge, panel, "From" label), never in
  arrange, never on the unmocked-route check; without it the file passes; `yarn test` green.
- [x] **PA-4.1** (W1; PA-R301, R302): `PrimaryAgent` type and optional `primaryAgent` on `MeInfo`;
  `normalizeMePayload` keeps one with string `agentUrn` and `label` (optional `spaceId`, `source`,
  `stale`), drops a malformed one, and a live `/v1/me` without it clears the saved one (no fallback).
  Turns green the two `vam.me.test.ts` tests.
- [x] **PA-4.2** (W1; PA-R303, R304, R305, R306, R325, R331): Home choice. On a placeholder address
  that names no agent (`/`, the sign-in default, the index and unknown-path redirects, the Profile
  Back fallback), once the agent list has loaded and holds `primaryAgent.agentUrn`: make it the
  active agent and open `spaceId` on its newest thread from `GET /v1/spaces/{id}`, or `new` when it
  has none; with no `spaceId`, stay on `default`/`new` for that agent so the first run sends no Space
  id. Absent assistant, failed list, or assistant not listed: today's path. An address naming an agent,
  Space or thread wins (including `/agents/<slug>/workspaces/default/threads/new`). Both first-agent
  spots (AppLayout and `loadLiveAgents`) follow the same rule; the sidebar is unchanged. Turns green
  M1, M2, M4, M5.
- [x] **PA-4.3** (W2; PA-R313): Tauri `MeInfo` gains `primary_agent: Option<PrimaryAgent>`
  (camelCase, omitted when none); `vamd::put_my_primary_agent(host, key, body, idempotency_key)` over
  a new `authenticated_put_with_key`; command `put_my_primary_agent` beside `put_allowed_models`,
  registered. Tests `me_info_keeps_primary_agent`,
  `put_my_primary_agent_sends_the_idempotency_key_and_path` (`serve_once`), run with `cargo test` in
  `src-tauri` and pasted into the PR.
- [x] **PA-4.4** (W2; PA-R307, R308, R309, R310, R311, R312, R339): service
  `putMyPrimaryAgent(body, idempotencyKey)` (web `apiPut` with the header; Tauri command with
  `idempotencyKey`). "My assistant" section on the Profile page under Account details, anchor
  `my-assistant`: current `label` and "your pick" (`source: user`) or "the default" (`source: node`),
  or "None set, the app opens your agent list"; agents from `GET /v1/agents` (drafts marked as in the
  sidebar); for the chosen agent "Its default" then its Spaces from `GET /v1/spaces?agentUrn=` as
  served; save sends `{agentUrn}` or `{agentUrn, spaceId}` with a new key per save; "back to the
  default" sends an empty `agentUrn`; 200 stores the returned `primaryAgent` or none through
  `persistCurrentUser`. Refusals keep the old assistant shown and the stored identity unchanged, with
  owner decision 5's texts: 404 (either kind) plus list reload; 403 with `agent_access_required:` plus
  the Marketplace link (question 2); 409 with `space_agent_mismatch:` plus Spaces reload; anything
  else (403 or 409 without the marker, 500) the generic text. Turns green M3, M6, M7, M8.
- [x] **PA-4.5** (W3; PA-R315, R316, R317, R327, R328, R330, R334, R338): `fetchThreadInfo` reads
  `GET /v1/workspaces/{id}/threads/{thread}` when a thread opens, beside the history load, parsing
  `origin` and `children` and ignoring unknown kinds and states; a failed read shows the thread as
  today with no badge and no panel. Badge "Started by your assistant" only for `origin.kind:
  sub_agent`, linking to `fromThreadId` in `fromSpaceId` under `startedBy.agentUrn` (agent-less
  route when absent), tooltip `startedBy.label` when present. "Started from here" panel only for
  non-empty `children`, rows in served order with `label`, `agentLabel`, `state`; a tap opens
  `/agents/<agent>/workspaces/<spaceId>/threads/<threadId>`. Turns green M10, M11.
- [x] **PA-4.6** (W4; PA-R314, R326, R336, R340): stale banner on the chat page when
  `primaryAgent.stale` is true, worded "Your chosen assistant isn't available right now, so you're
  using <label>, the default." with "Choose another" to `/profile#my-assistant`; dismissal kept in
  session storage only; follows identity updates (`ME_UPDATED_EVENT`) so a pick answering
  `stale: false` removes it. No banner when `stale` is false or `primaryAgent` absent. Turns green M9.
- [x] **PA-4.7** (W4; PA-R318, R319, R329): `author` kept from user records through
  `ThreadRecord`, `ThreadChatMessage`, `ChatMessage` and `loadThreadHistory`; a `your_agent`
  bubble reads "From <author.label>", is not styled as the person's, and renders its text as plain
  text (never `ChatMarkdown`); `you` or no `author` unchanged. Turns green M12.

Group 2 (blocked on PA3: `delegation.json`, filled `children`, `your_agent` author, card events):

- [x] **PA-4.8** (W0b, scenarios; no requirement flips): M13 and M14 added to
  `e2e/my-assistant.spec.ts` as pending; the mock gains the run list, `GET /v1/runs/{id}/events` with
  host `outbox.card` events (card data copied from the lane's `delegation.json` and PA3's D1 output),
  a scripted sequence of thread reads with a read counter, and Playwright's clock to step 10 s. The
  four group 2 unit tests as `it.fails` (`check.test.ts` gets the eight-built-ins test beside the
  current seven one). Red for the right reason as in PA-4.0.
- [x] **PA-4.9** (W5; PA-R320): vendor VAM `spec/jig` from the lane byte for byte into
  `src/jig/spec/`; add `delegation.json` to the built-in list; add `"builtins/delegation.json"` to
  `SPEC_FILES` between `change_proposal` and `fix`; pin the new digest; the registry test becomes
  eight built-ins (the seven one is removed). Turns green the three R320 tests.
- [x] **PA-4.10** (W5; PA-R321, R322, R323, R332, R333, R335): `vam.delegation` painted through the
  existing Jig painter only from an `outbox.card` event with `source: host` whose data passes the
  built-in's input check; a later card with the same `card_id` replaces it where it stands; bad data,
  a `show` call or a non-host event paints nothing. Reload rebuilds host cards from finished runs'
  events through a host-card filter beside `toolCardEvents`, newest per `card_id`. Tapping the card
  (app chrome, not a Jig action) opens the child thread under the agent of the matching `children`
  entry, else the agent-less route. Turns green M13 and the three outbox/chatInbox tests.
- [x] **PA-4.11** (W6; PA-R337): while the open thread has a child `queued`, `running` or `waiting`,
  re-read the thread and the run list every 10 s and on window focus; stop when every child has
  ended; the card shows the `children` state of the same `threadId` when it differs. Turns green M14.
- [x] **PA-4.12** (W6; phase close, PA-R324): the closing pass of the spec's build order: M10, M11
  and M12 re-run with their thread-read, `children` and `author` bodies replaced by JSON captured from
  the VAM lane's PA3 (question 4), kept as fixture JSON under `e2e/fixtures/`. All fourteen scenarios
  green with no unmocked call: R324 met.

Each wave PR removes the pending marker (`test.fail` line, `it.fails`) of what it turns green and
never edits a scenario's `then`; a needed change is a spec change.

#### Waves

Before W1: the Squrell-App PR test workflow (owner decision 11) lands as its own PR (not a PA4
wave; Sonnet low, about 45 min). Until it lands, the build thread runs `yarn test`,
`yarn test:e2e --project='Desktop Web' e2e/my-assistant.spec.ts` and, for W2, `cargo test` in
`src-tauri`, and pastes the results into each PR; after it lands, CI runs the first two on every PR.
Squrell-App has no CI-tier parser, so the `CI:` line below just names what the wave turns green
(`e2e=` titles, `unit=` vitest tests, `cargo=` local Rust tests); the workflow runs the whole suite
regardless (tsc, vitest, and the mocked Desktop Web specs listed in question 3).

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | CI | Spec Status flip | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PA-4.0 | none (M1..M12 red, right reason) | none | Squrell-App | Sonnet low | ~150K tokens, 60 min | approval; lane cut | `CI: e2e=home-opens-on-the-assistant-space-and-latest-thread,home-opens-the-assistant-before-its-space-exists,home-without-an-assistant-opens-the-agent-list-as-today,home-falls-back-when-the-assistant-is-not-in-the-agent-list,another-agent-stays-one-tap-away,a-member-picks-their-assistant-and-home-follows,a-member-clears-their-assistant-back-to-the-default,an-assistant-pick-refusal-is-explained,a-stale-assistant-shows-the-default-banner,a-child-thread-shows-where-it-came-from,started-from-here-lists-the-children-and-opens-one,a-report-shows-as-from-the-other-agent (all pending) unit=src/types/vam.me.test.ts (pending)` | none | [x] | Squrell-App #50 |
| 1 | PA-4.1, 4.2 | M1, M2, M4, M5 | PA-R301 to R306, R325, R331 | Squrell-App | Sonnet medium (changes the start-up routing in two places, AppLayout and the chat context, with a race on the agent list) | ~300K tokens, 120 min | 0; workflow PR | `CI: e2e=home-opens-on-the-assistant-space-and-latest-thread,home-opens-the-assistant-before-its-space-exists,home-falls-back-when-the-assistant-is-not-in-the-agent-list,another-agent-stays-one-tap-away unit=src/types/vam.me.test.ts::keeps primaryAgent from /v1/me and drops a malformed one,src/types/vam.me.test.ts::a live /v1/me without primaryAgent clears the saved one` | VAM PR A (after W4) | [x] | Squrell-App #51 |
| 2 | PA-4.3, 4.4 | M3, M6, M7, M8 | PA-R307 to R313, R339 | Squrell-App | Sonnet medium (web and Tauri Rust, a new write command and four refusal paths) | ~300K tokens, 120 min | 1 | `CI: e2e=home-without-an-assistant-opens-the-agent-list-as-today,a-member-picks-their-assistant-and-home-follows,a-member-clears-their-assistant-back-to-the-default,an-assistant-pick-refusal-is-explained cargo=vamd::tests::me_info_keeps_primary_agent,vamd::tests::put_my_primary_agent_sends_the_idempotency_key_and_path (local)` | VAM PR A | [x] | Squrell-App #52 |
| 3 | PA-4.5 | M10, M11 | PA-R315, R316, R317, R327, R328, R330, R334, R338 | Squrell-App | Sonnet low (one new read and two display pieces in the chat page, existing patterns) | ~200K tokens, 90 min | 2 | `CI: e2e=a-child-thread-shows-where-it-came-from,started-from-here-lists-the-children-and-opens-one` | VAM PR A | [x] | Squrell-App #53 |
| 4 | PA-4.6, 4.7 | M9, M12 | PA-R314, R318, R319, R326, R329, R336, R340 | Squrell-App | Sonnet low (a banner and a bubble label; the plain-text rule is a one-branch render, reviewed by the orchestrator) | ~200K tokens, 90 min | 3 | `CI: e2e=a-stale-assistant-shows-the-default-banner,a-report-shows-as-from-the-other-agent` | VAM PR A: group 1 rows `met` (R324 stays pending) | [x] | Squrell-App #54 |
| 0b | PA-4.8 | none (M13, M14 red, right reason) | none | Squrell-App | Sonnet low | ~120K tokens, 45 min | **blocked on PA3 (delegation.json, filled children, your_agent author, card events)**; 4 | `CI: e2e=the-delegation-card-shows-and-updates-in-place,a-running-child-refreshes-until-it-ends (pending) unit=src/utils/outbox.test.ts,src/utils/chatInbox.test.ts,src/jig/check.test.ts (pending)` | none | [x] | Squrell-App #55 |
| 5 | PA-4.9, 4.10 | M13 | PA-R320, R321, R322, R323, R332, R333, R335 | Squrell-App | Sonnet medium (vendored spec and digest, the host-only card rule, reload hydration in the chat context) | ~300K tokens, 120 min | 0b; **blocked on PA3** | `CI: e2e=the-delegation-card-shows-and-updates-in-place unit=src/jig/specDigest.test.ts::matches the digest pinned from vam,src/jig/specDigest.test.ts::holds exactly the files the digest covers,src/jig/check.test.ts::loads the eight built-ins and the 14 primitives,src/utils/outbox.test.ts::paints vam.delegation only from a host card event,src/utils/outbox.test.ts::paints nothing for a vam.delegation card whose data fails the check,src/utils/chatInbox.test.ts::keeps host vam.delegation cards from a finished run's events` | VAM PR B (close) | [x] | Squrell-App #56 |
| 6 | PA-4.11, 4.12 | M14; M10, M11, M12 again on captured PA3 JSON | PA-R337, R324 | Squrell-App | Sonnet medium (timers, window focus and a stop condition that must not leak reads) | ~250K tokens, 90 min | 5; **blocked on PA3** (needs `your_agent` from PA-3.8) | `CI: e2e=a-running-child-refreshes-until-it-ends,a-child-thread-shows-where-it-came-from,started-from-here-lists-the-children-and-opens-one,a-report-shows-as-from-the-other-agent (and every other title in e2e/my-assistant.spec.ts)` | VAM PR B: group 2 rows and R324 `met` | [x] | Squrell-App #57 |

Waves run one after another on the Squrell-App lane. Group 2 waits for PA3's JSON on the VAM lane;
W1 to W4 do not wait for PA3 at all.

**Status:** verified 2026-12-02. All PA-R301..R340 `met`; the fifteen scenarios in
`e2e/my-assistant.spec.ts` green in strict mode with no pending marker and no unmocked call; M10 to M12
re-run on JSON produced by PA3's serializers at VAM `0bf3400` (`e2e/fixtures/pa3/`, one documented
hand edit for R329's no-author case); whole-phase spec review clean; spec set to `status: verified`.
The two R313 Rust tests run locally only (`cargo test` in `src-tauri` is not in the app's CI).
Follow-ups (not blocking): drop the unused `pending` helper in the scenario file; a child row with no
`agentUrn` falls back to slug `assistant` in the panel but to the agent-less route on the card tap;
`MyAssistantSection` stores the new pick only when `me` is loaded; the picker does not mark drafts
(owner decision 4, no requirement). Release order (question 6): the Squrell-App release PR opens only
after VAM's primary-agent release merges to `main`.

**Team checklist — Phase PA4** (about 15 minutes; Squrell App against a vamd from `feat/primary-agent`)

Setup: deploy vamd from `feat/primary-agent` and build the app from Squrell-App `feat/primary-agent`.
Have one member with two agents (A and B), where A's policy names `builtin:delegate_run` and the member
has access to B.

1. Open **Profile, My assistant**: it shows the node default (or "None set, the app opens your agent
   list"). Pick A with its default and save. **See:** "Your own pick".
2. Restart the app. **See:** it opens on A's Space and newest thread (or a new chat if none).
3. Tap B in the sidebar. **See:** B opens and stays open.
4. Ask A to hand a small job to B and approve the hand-off. **See:** a card in A's thread with B's name,
   the job title and `running`; under the thread, "Started from here" lists the child.
5. Wait without touching anything. **See:** within about 10 seconds of B finishing, the card and the row
   show `done`, and A's thread gets a bubble labelled "From B" in plain text.
6. Reload the thread. **See:** the same single card at `done`.
7. Tap the card. **See:** B's child thread opens, with "Started by your assistant" linking back to A's
   thread.
8. Remove your access to A (or archive A) and reopen the app. **See:** the banner "Your chosen assistant
   isn't available right now, so you're using <default>, the default." Dismiss it, restart the app, and
   it is back.
9. Choose "Use the default" in My assistant. **See:** "The default", and the banner is gone.

Report: pass, or the step number with a screenshot.

#### Open questions (each with a default)

1. **Pending marker.** The repo already has one (agent access W0): `test.fail(!strict, ...)` with a
   strict env switch, vitest `it.fails`, Rust `#[ignore]`. Default: use it (switch
   `MY_ASSISTANT_STRICT=1`, reason text "not built yet", no ids), not `test.fixme`, which skips the
   test and cannot show it is red for the right reason.
2. **"A link to its Marketplace page" on a 403** (PA-R312). The app has no address for one agent's
   Marketplace page. Default: link to the Agents browse tab, `/marketplace/agents`, where the agent's
   card and its Request button are; no new app route. A deep link to the agent is later.
3. **Where the workflow PR lands.** Settled by the build thread: Squrell-App #49 into the new
   Squrell-App lane `feat/primary-agent` (cut from `main` 7d49aa7), so no merge to `main` is needed
   before W1; it reaches `main` with the PA4 release. Desktop Web is red on `main` today (10 tests need
   a live node or outside host), so the workflow runs only fully mocked specs: `agent-access`, `apps` and
   `my-assistant` (`connector-admin-client` leaks to the saved live node and times out on a runner).
   The PA4 mock must therefore answer every vamd path itself (PA-R324).
4. **"One pass against the lane's real PA3 JSON" at close.** Default: capture the thread reads,
   messages and run events from a PA3 scenario run on the VAM lane (D1) as fixture JSON and re-run
   M10 to M12 on them with the same mock; no live vamd in Squrell-App tests.
5. **When group 2 starts.** The spec waits for all four PA3 pieces (PA-3.6 brings `delegation.json`,
   filled `children` and card events; PA-3.8 brings `your_agent`). Default: as the spec says, W0b
   starts once PA-3.8 has merged on the VAM lane. Option: start W0b and W5 after PA-3.6, and only W6
   waits for PA-3.8.
6. **Release order.** The app treats a missing `primaryAgent` as today, but the picker's PUT would
   answer 404 on a node without PA1. Default: the Squrell-App release PR opens only after VAM's
   primary-agent release has merged to `main`.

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
| 2026-12-02 | PA3 | PA3 breakdown drafted (11 scenarios, W0 + 8 build waves, harness additions in W0), awaiting approval |
| 2026-12-02 | PA3 | Plan approved by Roshan; main merged into the lane (#278) |
| 2026-12-02 | PA3 | W1: run sources `delegate:`/`report:`, loop guard on any non-NULL source, `delegations` table, `VAMD_MAX_DELEGATIONS_PER_TASK`, `delegate_run` offered on an exact allow/ask rule and asked on the approval card (W1 stub answers `delegate_unavailable:`) (R201, R202, R218, R219 met). D2 active (mock rule for the deny note fixed); D1, D3-D11 `expectFail` moved to the W1 stub's step, class `scenario`. Green 1 (+7 regression), red 10 (right reason), fix cycles 1, about 90 min |
| 2026-12-02 | PA3 | W2: the checks after Allow in `delegation::check` (source and shared App, shape, self, access, `threadId`, limit; hidden answers through the missing-agent constructor) with the stub kept as `delegate_unavailable:` (R203, R205, R206, R207, R209 met; R204 waits for D3 in W3, R208 for D6 in W4). D4, D5 active (mock rule keyed on the "did not complete" resume note); D1, D3, D6-D11 stay red at their W1 step, no `expectFail` moved. Green 3 (D2, D4, D5, +6 regression), red 8 (right reason), fix cycles 2 (mock rule, stub text), about 90 min |
| 2026-12-02 | PA3 | W3: `delegate_run` records the child before it answers (one transaction: target default Space or named thread's Space, `sub_agent` thread with origin ids, PENDING run `delegate:<parent>`, `delegations` row with a caller copy, limit re-counted) and the queue starter's pass starts it through `start_run` as the re-checked caller; reads show `origin` from/startedBy; `task_start` source `delegate`. New additive columns `run_requests.caller_json`, `delegations.caller_json`. A busy target Space leaves the child PENDING (answer `started`) until W5. R204, R211, R212 met; R210, R213, R214, R220 held. D3 active; D11 `expectFail` moved to when.6 (product, report run is W6); D6 to when.1 (product); harness ends unfollowed child runs at cleanup. Green 1 (+14 regression), red 7 (right reason), fix cycles 2 (stale mock resume rule, leftover child session), about 120 min |
| 2026-12-02 | PA4 | PA4 breakdown drafted (14 Playwright scenarios; group 1: W0 + 4 build waves; group 2: W0b + 2 waves, blocked on PA3), awaiting approval |
| 2026-12-02 | PA4 | Group 1 done in Squrell-App lane `feat/primary-agent`: #49 PR test workflow (tsc, vitest, mocked Desktop Web), #50 W0 (12 scenarios), #51 W1 Home on the assistant (review fix: Home only on agent-less addresses, + regression test), #52 W2 My assistant section + Tauri command, #53 W3 badge + Started from here (review hardening: ids validated before linking), #54 W4 stale banner + From bubbles. Group 1 requirements `met` (R324 waits for close). Green 13/13 strict, red 0, fix cycles 2 (CI-only mock gaps), about 3 h. Group 2 (W0b, W5, W6) waits for PA3 JSON |
| 2026-12-02 | PA4 | Group 2 and close in the Squrell-App lane: #55 W0b (M13, M14 + 4 unit tests pending; sync fix in the stale banner scenario), #56 W5 vam.delegation card (vendored delegation.json, host-only, reload via `hostCardEvents`, tap), #57 W6 10 s refresh while a child is live + M10-M12 on PA3 serializer JSON. Phase verified: green 15/15 strict (3 runs), red 0, fix cycles 2 (a CI timer leak in DashboardChatView, a W0b unit test that could never turn green), group 2 about 1.5 h |
| 2026-12-02 | PA3 | W5: a busy target Space queues the child behind the live task as a whole run (queue row adopts the child's PENDING run, never a steer), answer and row `queued`, 24 h `not_after` expiry in the queue pass, start-time re-checks (caller copy, Space gone, agent access) → `not_started` with a host reason; W4 follow-ups (replay answers the stored state via additive `delegations.answer_state`, explicit `queued`→`running` at adoption, unreadable child kept in `children`); stop keeps queued children (R215). R215, R216 met; R217 held for D9 (W6, Proves names the W5 unit tests, class A). D8 active; D9 red at then.0 (right reason, expectFail unchanged). Green 1 (+10 regression), red 2 (D9, D11, right reason), fix cycles 1 (clippy large enum variant; three trigger scenarios needed a short `--out` for the HSP socket path), about 90 min |
| 2026-12-02 | PA3 | W6: report back (`delegation/report.rs`): one report per child, `reported_at` and the PENDING `report:` run in one transaction, from the end writes, the receipt's issue and the start and receipt sweeps (60 s no-receipt wait as a due condition); report as the person (caller copy) and the parent Space's agent, a busy parent Space queues it whole (W7 hook); fenced `<vam:report>` message (host attributes, neutralised title and reply, 8 KiB cap); `your_agent` author on reports (child agent) and children's messages (assistant, decision 7, R210 class A); undelivered report = outbox event on the child run; W5 follow-ups (fail closed on a lookup error, full queue reads `not_started`); delegated default Space named by the agent's name (D11 then.1). Additive columns `delegations.report_run_id`, `report_digest`. R210, R213, R221, R223, R225, R230 met; R217, R220, R224, R226, R227 held: D9 (then.6, run count) and D1 (then.5, every task_start) are red at a `then` that contradicts R213/R224, owner to decide. Green D11 (+6 regression), red 2 (held at the `then`), fix cycles 3 (Space label, expectFail class, sweep count), about 120 min |
| 2026-12-02 | PA3 | W7: waiting reports join into one task while they wait (at enqueue, in the transaction of the conditional `reported_at` write, so no run is made and then deleted): one user message, one `<vam:report>` fence per child in end order, `runs.source` and `task_start` source name the oldest child, `report_run_id` of every child points at the joined run, `author` names the agent or lists the agents with no `agentUrn` (decision 8); the starter marks a start before it reads the message, and a join checks PENDING, no session and not starting, else it makes its own run. A stop keeps queued `report:` tasks with `delegate:` ones (`discard_run_inbox`) while the person's messages are discarded. W6 follow-ups: `neutralise` strips fillers across the whole tag token, `agent_authors` looks up only the page's records (a run's first message is still read over the whole thread), an API test for `your_agent` on a child's first message. Harness: `thread-records.and` takes the same placeholders as `contains` (D10 then.2 uses `{{urn:k2}}`; no `then` edited). R228, R229 met. Green D10 (+5 regression, D9 held red at then.6 as before), red 0 new, fix cycles 1 (the `and` placeholder), about 90 min |
| 2026-12-02 | PA3 | W8: receipt host-tier fields beside `requestTrigger` (`delegations`, `requestDelegate`, `requestReports`; ids and digests only; absent when empty so old receipts verify; vam-security test covers the signed tamper), OpenAPI (`task_start` source kinds, `your_agent` author, optional `agentUrn`) and SDK regen (`check:gen`, `typecheck` green), docs (tools, run-receipt, turn-commits). W7 follow-ups: one `report_undelivered` per joined child; fences in child end order; an unreadable queue row refuses the join (own run). R232 met; R231 stays pending because its proving scenario D1 is still held at then.5 (R224 contradiction, owner to decide); the 13 other row-8 scenarios pass, the queued-access one stays red at its held then.6. Fix cycles 0, about 150 min |
| 2026-12-03 | PA3 | Phase close: owner card applied (D9 then.6, D1 then.5; runner `thread-records.any`); D1 and D9 active and green; R217, R220, R224, R226, R227, R231 met; spec verified; team checklist written. |
