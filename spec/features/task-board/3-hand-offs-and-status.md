---
feature: Task board
code: TB
lane: task-board (branch feat/task-board)
phase: TB3
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation; Roshan confirmed in thread 2026-12-10 03:53Z
design: design/task-board.md (§2 rules 1 and 2, §8 Data delegations.plan_step and requests.plan_step, §9 delegate_run/ask_person and GET /v1/runs/{id}/status, §10, §11 rows 4 and 5, §5 TB3; question 3)
depends_on: [TB1]
tracker: .cursor/workstreams/task-board.md
new_routes:
  - GET /v1/runs/{id}/status (approved T1, Roshan 2026-12-09)
changed_routes: []
locked_decisions_relied_on:
  - T1 (Roshan 2026-12-09): status route with fixed lines, no model
  - T3 (Roshan 2026-12-09): `step` argument on hand-off tools; old calls stay valid
  - Primary agent: delegations table and report path; delegation limits unchanged
  - Ask a colleague: requests table, 14-day expiry, report task on the asker's thread
  - Ledger rule N0: host records move linked steps; the model's tick is kept apart
---

# TB3: Hand-offs and status

Notes: read against VAM main `0ae71a9`. Delegation state changes go through
`set_delegation_state` (`delegation.rs:186`); request ends through `end_request`
(`requests.rs:429`). The run read is `GET /v1/runs/{id}` (`api/mod.rs` RunPathKind::Status);
`/status` is a new suffix on the same wildcard.

## Intent

The agent can say which board step a hand-off is for. vamd links the step to the delegation or
request and moves it from its own records: in progress when the hand-off starts, done when the
report or reply arrives, failed or blocked when it fails, is declined or expires. A new status
route answers "where are you?" from stored rows with fixed lines and no model call.

## Out of scope

- `background_start` (lane 7); the summary sentence and `ASK` (second cut); the stream (TB4); the
  app (TB5).
- Any change to delegation limits, approval flow, report text or request expiry.

## Allowed routes

`GET /v1/runs/{id}/status` (new, `openapi.yaml` gains it). No other route.

## Requirements

### Linking

**TB-R24.** WHEN vamd starts THE SYSTEM SHALL have nullable `plan_step TEXT` on `delegations` and `requests`, added when missing.
Unit test: `plan_step_columns_added` (new)
Status: met

**TB-R25.** WHEN `delegate_run` or `ask_person` is called THE SYSTEM SHALL accept an optional string `step` in its schema and call check; calls without it behave exactly as today.
Scenario: existing delegation and ask-colleague scenarios stay green; unit test `hand_off_schemas_accept_step` (new)
Status: met

**TB-R26.** WHEN the call names a `step` that exists on the calling thread's board and the hand-off row is recorded THE SYSTEM SHALL store the step in `plan_step`, set the board row's `link_kind` (`delegation` or `request`) and `link_id` (child run id or request id), set `assignee` to `agent:<agent label>` or `person:<user id>` when the agent left it `self`, set `state` to `in_progress`, bump the board version, and emit `plan.snapshot` and `plan.step` with `by: "host"`.
Scenario: `a-delegated-step-ticks-itself-off` (new), `a-step-asked-of-a-colleague-ticks-itself-off` (new)
Status: met

**TB-R27.** WHEN the named `step` is not on the board THE SYSTEM SHALL record the hand-off unlinked and add to the tool result the line `step "<id>" is not on the board, not linked`.
Scenario: `a-hand-off-to-an-unknown-step-goes-ahead` (new)
Status: met

**TB-R28.** WHEN a step is already linked and another hand-off names it THE SYSTEM SHALL link the newer hand-off and keep the older one's row unchanged (the board follows the latest).
Unit test: `relink_follows_latest_hand_off` (new)
Status: met

### Host ticks

**TB-R29.** WHEN a linked delegation's state becomes `done` THE SYSTEM SHALL set the step `completed` with line `Step {n} done by {agent label}`; `failed` or `not_started` SHALL set it `failed` with line `Step {n} failed: {agent label} {reason, cut to 80 chars}`; `queued` SHALL keep `in_progress` with line `Step {n} waiting: {agent label} is busy`.
Scenario: `a-delegated-step-ticks-itself-off` (new; done path); unit tests `delegation_states_move_the_step` (new)
Status: met

**TB-R30.** WHEN a linked request ends `replied` THE SYSTEM SHALL set the step `completed` with line `Step {n}: {display name} replied`; `declined` or `expired` SHALL set it `blocked` with line `Step {n} blocked: {display name} declined` or `... request expired`; `closed` SHALL leave the step unchanged.
Scenario: `a-step-asked-of-a-colleague-ticks-itself-off` (new; replied path); unit test `request_ends_move_the_step` (new)
Status: met

**TB-R31.** WHEN vamd moves a linked step THE SYSTEM SHALL keep `agent_state` unchanged, bump the board version, append `plan.snapshot` and `plan.step` (`by: "host"`) to the parent run's outbox (or, when the parent run has ended, to the run that last wrote the board), and never take text from the report or reply into the line.
Unit test: `host_tick_lines_carry_no_report_text` (new)
Status: met

**TB-R32.** WHEN the agent writes a state for a linked step through `todo_write` THE SYSTEM SHALL store it as `agent_state` only (TB-R8), so the host state stays shown.
Scenario: `a-delegated-step-ticks-itself-off` (new; agent ticks it early, board keeps host state until the report)
Status: met

### Status route

**TB-R33.** WHEN `GET /v1/runs/{id}/status` is called THE SYSTEM SHALL apply the same auth, scope and visibility as `GET /v1/runs/{id}` (401, 403, 404 alike) and answer 200 with `runId`, `state`, `elapsedSec`, `currentStep` (first `in_progress` step or null), `lastTool` (`name`, `at` from the run's last `tool.invoked` event, or null), `waitingOn[]`, `spend` (`costMicros`, `tokens` from the run's model rows), `steps[]` and `lines[]`.
Scenario: `where-are-you-is-answered-without-a-model-call` (new; asserts no inference call during the request)
Status: met

**TB-R34.** WHEN building `waitingOn` THE SYSTEM SHALL list, oldest first, the run's pending approvals (`approval`), open question cards (`question`), open linked or unlinked requests from the run (`request`) and live delegations (`delegation`), each with `id`, `label` (agent label, person's display name or tool name) and `since`.
Scenario: `where-are-you-is-answered-without-a-model-call` (new; one pending delegation); unit test `waiting_on_kinds` (new)
Status: met

**TB-R35.** WHEN building `steps[].line` and `lines[]` THE SYSTEM SHALL use fixed templates over stored rows only (state, assignee label, times, counts), never tool results, model text or board notes beyond `content` cut to 120 chars; `lines[]` holds the current step line, then one line per `waitingOn` entry, at most 10 lines.
Unit test: `status_lines_use_templates_only` (new)
Status: met

**TB-R36.** WHEN the run has ended THE SYSTEM SHALL answer with its final state, the board of its thread, `currentStep` and `lastTool` as last known, and an empty `waitingOn`.
Unit test: `status_of_an_ended_run` (new)
Status: met

**TB-R37.** THE SYSTEM SHALL serve the status route without starting, waking or messaging the guest and without any inference call, and answer within one store read path (no thread log read).
Scenario: `where-are-you-is-answered-without-a-model-call` (new)
Status: met

**TB-R38.** WHEN TB3 ships THE SYSTEM SHALL document `step` on both tools, host ticks and the status route (`openapi.yaml`, agent tools and runs docs).
Check: docs CI
Status: met

## Scenarios (new)

- `a-delegated-step-ticks-itself-off`: board of 2 steps; `delegate_run {step: "2"}`; child reports; step 2 `completed` by host; early agent tick kept as `agentState`.
- `a-step-asked-of-a-colleague-ticks-itself-off`: `ask_person {step: "1"}`; colleague replies; step 1 `completed`.
- `a-hand-off-to-an-unknown-step-goes-ahead`: `step: "9"`; delegation runs; result has the not-linked line.
- `where-are-you-is-answered-without-a-model-call`: slow task with a live delegation; `/status` lists the step, last tool and the delegation; mock records no extra model call.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | TB-R26 | A | pending coordinator | W4 PR | The assignee vamd writes is `agent:<label>` with each run of white space in the label turned into `_` and cut to 64 chars, so it fits the assignee form of TB-R4; the line shows the label as it is. |
| 2026-12-10 | TB-R26, TB-R32 | A | pending coordinator | W4 PR | A `todo_write` on a linked step that leaves `assignee` at the default `self` keeps the assignee vamd set; any other assignee the agent writes stands. Without this the agent's early tick would erase who has the step. |
| 2026-12-10 | TB-R26 | A | pending coordinator | W4 PR | The link and `plan_step` are written in the same store step as the hand-off row, and a board failure leaves the hand-off unlinked and never fails it. The `plan.step` line is `Started step {n} of {total}: {content} ({label})`. A duplicate `ask_person` (nothing recorded) links nothing. |
| 2026-12-10 | TB-R27 | A | pending coordinator | W4 PR | The not-linked line is its own line after the tool result's JSON, so it reads as the spec words (quotes are not escaped). |
| 2026-12-10 | TB-R31 | A | pending coordinator | W4 PR | Host events go to the parent run's outbox while it lives; when it has ended, to the run that last wrote the board (the highest board version's `run_id`, which a host write also sets). |
| 2026-12-10 | TB-R33 | A | pending coordinator | W4 PR | `lastTool.at` is read from a new nullable `workflow_outbox.at` column (unix seconds) that the trajectory event writer sets; an event from before reads null. The route's auth is exactly the run read's (`runs:write` for a person; `runs:start` for an App key, which reads only its own App's runs, any other run a 404), the design's `runs:read` wording notwithstanding. This widens the App-key allowlist by one read-only route, `GET /v1/runs/{run}/status`; no other route or method is added. |
| 2026-12-10 | TB-R25 | A | pending coordinator | W4 PR | `step` is at most 64 characters; a longer text is refused as a tool error (`delegate_invalid` or `request_invalid`) before anything is stored. |
| 2026-12-10 | TB-R35 | A | pending coordinator | W4 PR | When the run has no `in_progress` step, `lines[]` starts with the first `waitingOn` line (or is empty); no line is made up. |

No class B change.
