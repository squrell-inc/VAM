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
| PA2 | Thread tree fields: `origin`, `children`, `author`, `task_start.source` for person and schedule threads | S | nothing (beside PA1) | not drafted |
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

- [ ] **PA-1.0** (W0, harness and scenarios; PA-R2 to R7, R9 to R30, R32): S1 to S8 as `pending` with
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
- [ ] **PA-1.1** (W1; PA-R1): nullable `users.primary_agent_urn`, `users.primary_space_id`
  (`users.rs`), `node_operator_settings.default_primary_agent_urn` (`allowed_models.rs`); store
  get/set for the user pair (written together, cleared together) and the node default. Unit test
  `primary_agent_columns_are_added_and_read_null` on an existing database.
- [ ] **PA-1.2** (W1; contract of PA-R2 to R24): proto `PrimaryAgent {agent_urn, label, space_id
  (optional), source, stale}`, `GetMeResponse.primary_agent = 10`, request/response messages for the
  three routes; baseline regenerated; `docs/api/openapi.yaml` (`GetMeResponse.primaryAgent`,
  `PrimaryAgent` with `spaceId` optional, `PUT /v1/me/primary-agent`, `GET|PUT /v1/node/primary-agent`
  with `agentUrn: null`, the 400/403/404/409/422 answers).
- [ ] **PA-1.3** (W2; PA-R2 to R9): one resolver (new `primary_agent.rs`) used by `GET /v1/me` and
  both PUT answers: stored pick usable for the caller → `source: user`; else usable node default
  (`stale` true when a pick or stored Space exists); else absent. Pick never rewritten on read.
  `label` per decision 13; `spaceId` = stored Space, else a read-only lookup of the agent's default
  Space (new non-creating function beside `default_space` in `spaces.rs`), absent when none.
  Files: `primary_agent.rs`, `spaces.rs`, `api/me.rs`. Unit tests per branch, including
  `me_primary_falls_back_when_the_space_is_gone` (PA-R8).
- [ ] **PA-1.4** (W2; PA-R10 to R16, R24): `PUT /v1/me/primary-agent` (`api/me.rs` or new
  `api/primary_agent.rs`, `api/mod.rs`): key required (presence, as allowed-models); empty
  `agentUrn` clears both; agent through `get_agent_record_visible` (404 equal text, 403
  `agent_access_required:`); `spaceId` through `space_for_route` (404) then binding check
  (409 `Conflict` with `refuse("space_agent_mismatch", …)`); nothing stored on any refusal; 200
  answers the resolver's `primaryAgent` (absent when none).
- [ ] **PA-1.5** (W1; PA-R17 to R24, R32): `GET|PUT /v1/node/primary-agent` (new
  `api/node_primary_agent.rs` or beside `api/allowed_models.rs`, `api/mod.rs`): `brokers:admin` on
  both; GET `{agentUrn, label}` or `{agentUrn: null}`; PUT key required, empty clears, missing 404,
  no released version 422 `not_released:` (a direct `ApiError` as `api/threads.rs:125`, or a new
  error variant mapped once in `api/error.rs`); default unchanged on refusal.
- [ ] **PA-1.6** (W3; PA-R25 to R27): `vam pa`, `vam pa set <agent> [--space <sp_id>]`, `vam pa clear`
  (new `cmd/pa.rs`, `main.rs`), `<agent>` through `access::resolve_agent`; human and `--json`
  output; hints for `space_agent_mismatch:` and `not_released:` in `http_error.rs`; unit tests for
  formatting and hints.
- [ ] **PA-1.7** (W3; PA-R28 to R30): `vam node pa [set <agent> | clear]` (`cmd/node.rs`); docs: the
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
| 0 | PA-1.0 | none (S1..S8 red, right reason) | vam | Sonnet low | 60 min | approval | `CI: scenarios=<S-all>,<R-me>,<R-mkt>` | [ ] | |
| 1 | PA-1.1, 1.2, 1.5 | S5 | vam | Sonnet medium (migration, proto and baseline, two new routes) | 90 min | 0 | `CI: scenarios=<S-all>,<R-node>,<R-me> tests=workspace` | [ ] | |
| 2 | PA-1.3, 1.4 | S1, S2, S3, S4, S8 | vam | Sonnet medium (new route, resolver logic the plan cannot fully pin; not high: it reuses the frozen access and Space helpers and adds no new boundary) | 120 min | 1 | `CI: scenarios=<S-all>,<R-me>,<R-mkt>` | [ ] | |
| 3 | PA-1.6, 1.7 | S6, S7 | vam | Sonnet low (one crate, existing CLI patterns) | 60 min | 2 | `CI: scenarios=<S-all>,<R-cli>` | [ ] | |
| 4 | PA-1.8 | none in VAM (vam-marketplace CI) | vam-marketplace | Sonnet low | 30 min | 2 (routes frozen); **merge held until every node runs the agent access release** | none in VAM; repo CI `validate.yml` | [ ] | |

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

## Explicitly later

- Re-copying the vendored `marketplace-squrell` fixture once `squrell-pa` merges.
- Part 2 assignments and people search (README backlog row "Primary agent").

## Progress log

| Date | Phase | What landed (end with the scoreboard: scenarios green, red, fix cycles, wall time) |
|---|---|---|
| 2026-12-02 | PA1 | Tracker opened; PA1 breakdown drafted (8 scenarios, 5 waves), awaiting approval |
