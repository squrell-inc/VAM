---
feature: harness-hardening
code: HH (HH7 uses HH-R70 to R89)
lane: fix/harness-hardening
phase: HH7
title: Spend limit and run cost on the receipt
status: approved
approved_by: Roshan (owner), decision card in thread "Spec the spend limit with run cost (HH7)", 2026-12-15 17:58Z, "Approve as recommended": yes to questions 1 to 3
approved_at: 2026-12-15
design: design/harness-hardening-part-3.md (all sections; question answers 1 to 3)
also_from: Squrell App live chat scope Part 4 (receipt cost fields, approved by Roshan 2026-12-15 12:10Z, to land inside HH7), https://claude.ai/artifact/YavUHY3sHdovko4By7HzVt
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 3)
tracker: .cursor/workstreams/harness-hardening.md (made at /build)
depends_on: HH2 (job mode fix, verified)
new_routes: []
changed_routes: []
new_protocol:
  - Harness switches `loop.maxRunTokens` and `loop.maxStepTokens` (approved in the scope, 2026-12-14 19:14Z).
  - Receipt `metering.ceilingHit` (approved in the scope, 2026-12-14 19:14Z).
  - Receipt `metering.costMicro`, `metering.unpricedCalls` and per-model `costMicro` (approved by Roshan, 2026-12-15 12:10Z).
locked_decisions_relied_on:
  - vamd counts every served model call in `run_models`, per run, model and role, with `cost_micro` and `model_id` (MR-R23); a row with `model_id` empty and `cost_micro` 0 is unpriced (the node usage rule, `model_usage.rs`).
  - Every job-mode request carries the job lane hint with the step id in `reason` (LV-R22); a failed job request ends job mode and the main loop goes on (LV-R24).
  - Advisor, judge, helper, reader and job calls are recorded under their own role (judge-advisor JA1, LV-R27).
  - An App key cannot send a raw harness; the catalog profile default applies (AS-R32).
  - A typed denial with reason `QUOTA` in a `vam.v1.policy.decided` event becomes a gap note (GN-R3).
  - Receipt verification reads the emitted JSON, never the proto, so new fields do not break older verifiers (`receipt.proto` header). The JSON block is `metering`; `spend` is its proto name.
  - The guest reads the harness record with unknown fields refused (`Harness::from_inputs`), so a switch that sits in every record breaks every older guest.
---

# HH7: Spend limit and run cost on the receipt

Notes: line numbers are VAM `fix/harness-hardening` at `99e7bbf`.

## Intent

One rc.7 run burned 1.29M tokens and nothing stopped it. This phase gives every run a token
ceiling (2M) and every job step a smaller one (300k), enforced by vamd, with a clean stop and a
receipt line saying which ceiling was hit. It also puts the run's cost on the receipt, per model
and in total, with a count of unpriced calls, so the Squrell App (LU4) can show tokens and cost
under each answer.

## Out of scope

- A money ceiling. The agent spec's `max_financial_budget` keeps working as it does.
- Any new route, table or error code. A thread usage route (approach B of the cost page).
- Showing cost anywhere: `vam receipt show`, the App (LU4) and dashboards are later.
- Counting memory embedding calls toward the ceiling (design answer 3).
- Changing which profile a run gets (HH11) or the App switches.
- Pricing rules: cost is what `run_models` already holds.

## Requirements

### Switches

**HH-R70** WHEN a run's raw harness sets `loop.maxRunTokens` or `loop.maxStepTokens` THE SYSTEM
SHALL accept 0 or a whole number from 100,000 to 50,000,000 (run) and 0 or 20,000 to 5,000,000
(step), record it on the run like any other switch, and answer any other value with today's 400
`harness switch '<name>' must be between <lo> and <hi>`.
Proves: Unproven (unit tests in `vam-spec` `harness.rs` beside `present_levers_accept_their_range_and_refuse_outside_it`, with a range rule that also takes 0: 0, 99,999, 100,000, 50,000,000, 50,000,001 for the run; 0, 19,999, 20,000, 5,000,000, 5,000,001 for the step)
Status: pending

**HH-R71** WHEN a run takes any built-in profile THE SYSTEM SHALL use `loop.maxRunTokens`
2,000,000 and `loop.maxStepTokens` 300,000, raise each profile's version to 0.1.2 (so every
profile digest changes), and leave the two switches out of the harness record while they hold
these defaults, like `loop.jobMinSteps`, so an older guest can still read a default run's record.
No profile ships with 0. App runs get these defaults (AS-R32 unchanged).
Proves: Unproven (unit tests: resolved defaults per profile; `BASE_VERSION` and `OPEN_VERSION` 0.1.2 and the tests that pin 0.1.1 and the base digest updated; a default record has no `maxRunTokens` or `maxStepTokens` key; an override to another value is in the record and in `overrides`; an override equal to the default gives no `overrides` entry)
Status: pending

**HH-R72** WHEN either switch is 0 THE SYSTEM SHALL apply no ceiling of that kind.
Proves: Unproven (unit test on the ceiling check: 0 never refuses)
Status: pending

### Run ceiling

**HH-R73** WHEN a model call arrives at vamd for a run whose total tokens are at or over its
`loop.maxRunTokens` THE SYSTEM SHALL refuse the call before a provider is called or anything is
charged, with error code `RESOURCE_EXHAUSTED`, a message that starts with the shared prefix
`run_token_ceiling:` and reads `run_token_ceiling: run token ceiling reached (<N> of <M> tokens)`,
and a typed denial with reason `QUOTA` in the error details. The total is prompt plus completion
tokens of every `run_models` row of the run except memory embedding rows (HH-R74). A call already
being served when the total crosses the ceiling finishes.
Proves: a-run-stops-at-its-token-ceiling; unit test at N = M (refused) and N = M - 1 (served)
Status: pending

**HH-R74** WHEN the memory layer records embedding usage on a run THE SYSTEM SHALL record it
under role `embedding` (today `main`), so the run total can leave it out; the receipt shows it as
its own `model` row with role `embedding`, and it still counts toward the receipt's cost and
unpriced calls. (Question 3, approved.)
Proves: Unproven (unit tests in `memory_embedding.rs`: both writes use role `embedding`; ceiling total test: an `embedding` row is not counted)
Status: pending

**HH-R75** WHEN vamd cannot read a run's total THE SYSTEM SHALL check against its own count for
that run, kept by the session's broker for the session's life (the last total it read plus the
tokens it has served for the run since), log a warning, and serve the call only if that count is
under the ceiling; it SHALL serve without a check only when it has no count for the run yet, so
a run goes over its ceiling by at most one call.
Proves: Unproven (unit test with a failing total read: refuses on the kept count; serves once with no count)
Status: pending

**HH-R76** WHEN the guest gets a refusal whose message starts with `run_token_ceiling:` THE SYSTEM
SHALL end the run `FAILED` with the error `Stopped: this run reached its token ceiling of <M> tokens.`
(no `inference failed:` prefix), also when the refusal comes during a job step (it does not fall
back to the main loop). An older guest still stops, with today's `inference failed:` text.
Proves: a-run-stops-at-its-token-ceiling; unit test in `vam-runtime`: the refusal while a job step is open ends the run, not job mode
Status: pending

### Job step ceiling

**HH-R77** WHEN a request on the job lane (verified by the host as today, step id from the hint's
`reason`, LV-R22) arrives at vamd for a step whose tokens in this run are at or over
`loop.maxStepTokens` THE SYSTEM SHALL refuse it before a provider is called, with
`RESOURCE_EXHAUSTED`, a message `job_step_token_ceiling: job step token ceiling reached (<N> of <M> tokens)`
and a `QUOTA` typed denial, so the guest's existing LV-R24 path ends job mode with
`Job mode stopped at step <id>.` and the main loop goes on. The step's tokens are counted by the
session's broker, in memory, per run and step id, from the usage of the step's served job-lane
calls; main-lane calls never count; a new session starts the step counts again.
Proves: a-job-step-over-its-token-ceiling-falls-back; unit test on the per-step count
Status: pending

### Records

**HH-R78** WHEN vamd refuses a call of a run at a ceiling for the first time for that kind (run
or step) THE SYSTEM SHALL write one `vam.v1.policy.decided` event for the run carrying the
`QUOTA` denial, with subject `run token ceiling` or `job step token ceiling`; later refusals of
the same kind add nothing. The run's gap notes then show it as a `denial` note (GN-R3).
Proves: a-run-stops-at-its-token-ceiling
Status: pending

**HH-R79** WHEN a receipt is made for a run with an HH-R78 event THE SYSTEM SHALL put
`metering.ceilingHit` on it: `run` when a run-ceiling event exists, else `step`, read from those
events, so it holds across sessions with no new table or column. A run with no such event has no
`ceilingHit`.
Proves: a-run-stops-at-its-token-ceiling; a-job-step-over-its-token-ceiling-falls-back
Status: pending

**HH-R80** WHEN vamd first refuses a call of a run at the run
ceiling THE SYSTEM SHALL record the run's `budget.hit` notification through its own refusal hook
(not the money-budget hook) with a new budget point `tokens`; as today, a run has at most one
`budget.hit`, whichever point came first.
Proves: a-run-stops-at-its-token-ceiling
Status: pending

### Cost on the receipt

**HH-R81** WHEN a receipt is made THE SYSTEM SHALL put `costMicro` (micro-USD, integer) on each
`model` row, equal to that row's `run_models.cost_micro`.
Proves: a-run-receipt-shows-its-cost
Status: pending

**HH-R82** WHEN a receipt is made THE SYSTEM SHALL put `metering.costMicro`, the sum of the
model rows' `costMicro`, and `metering.unpricedCalls`, the calls of the run's model rows whose
`model_id` is empty and `cost_micro` 0 (the node usage rule); both are present, 0 allowed, on
every new receipt, and the receipt still signs and verifies offline.
Proves: a-run-receipt-shows-its-cost; unit test in `receipt.rs`: one priced and one unpriced row give the sum and the unpriced count
Status: pending

**HH-R83** WHEN HH7 closes THE SYSTEM SHALL have the receipt page (`docs/.../security/run-receipt.md`)
and the agent loop page (`docs/.../runtime/agent.md`) name the two switches, their defaults and
ranges, the stop message and the receipt fields `costMicro`, `unpricedCalls` and `ceilingHit`;
`receipt.proto` gains matching fields for documentation (`ReceiptSpend` 5 to 7, `ReceiptModel` 6),
since verification reads the JSON.
Proves: Unproven (documents; the wave's spec review checks them)
Status: pending

## New scenarios (W0)

- `a-run-stops-at-its-token-ceiling`: `needs: process`, `agent-plain`; chat with
  `harness: { loop: { maxRunTokens: 100000 } }`; the mock's first reply is a tool call with
  `usage: { promptTokens: 120000 }`, its second a text answer that must never be reached; then
  `run: failed`, the run error contains `Stopped: this run reached its token ceiling of 100000 tokens.`,
  receipt `metering.ceilingHit: run`, `metering.promptTokens: 120000` and `model.0.calls: 1`
  (the refused call was not served), one gap note of kind `denial` for the run, and one `budget.hit`.
- `a-job-step-over-its-token-ceiling-falls-back`: `needs: process`, `agent-with-todo-list`; chat
  with `harness: { loop: { jobMode: long, jobMinSteps: 2, maxStepTokens: 20000 } }`; mock rules as
  in `a-job-step-that-fails-twice-falls-back`, most specific first: `Job mode stopped at step 1.`
  answers text `Finished in the main loop.`; `Do step 1 only` answers a tool call with
  `usage: { promptTokens: 25000 }`; the plain rule writes the two-step plan. Then the thread holds
  `Job mode stopped at step 1.`, `run: succeeded`, receipt `metering.ceilingHit: step` and
  `review.jobCalls: 1`.
- `a-run-receipt-shows-its-cost`: `needs: process`, `agent-plain`; the admin prices `mock-model`
  with the `PUT /v1/node/models/mock-model` body of `an-operator-sees-cost-by-model-after-a-run`
  but `outputMicro: 0`; a chat whose reply reports `usage: { promptTokens: 20000 }`; receipt
  `model.0.costMicro: 20000`, `metering.costMicro: 20000`, `metering.unpricedCalls: 0`;
  `verify-receipt` passes.

Unpriced rows are proven by the `receipt.rs` unit test (the e2e node's mock record state varies
between scenarios). No existing scenario's `then` changes; unit tests that pin profile versions,
the base digest and embedding rows change.

## Spec changes to the design (declared, for Roshan's choice)

| Design text | Change | Class | Approval |
|---|---|---|---|
| Part 3 section 2 logic 3 and section 3 `ceiling_hit` writer: "the step ceiling is counted by the guest loop", "guest report (step)" | vamd counts job-step tokens from the verified job lane and refuses the call (HH-R77); the guest needs no step logic. The receipt's host part then holds only what vamd saw, and older guests get the step ceiling too. | B | Roshan 2026-12-15 (question 1, yes) |
| (new) `budget.hit` on the run ceiling | HH-R80 | B | Roshan 2026-12-15 (question 2, yes) |
| Part 3 section 2 logic 4 "memory embedding calls do not count" | Possible only if embedding rows get their own role `embedding` (they are recorded as `main` today); this changes their receipt row's role (HH-R74) | B | Roshan 2026-12-15 (question 3, yes) |
| Part 3 section 3 "Default 2,000,000 in every profile" | The defaults stay out of the record (HH-R71) so older guests keep reading default records; the version bump still changes every digest. | A | same behaviour |
| Part 3 section 6 "can't read the total: fail open for one call" | Fail open only with no count yet; otherwise check against vamd's own count (HH-R75). Closes the #485 review finding that repeated failed reads could let a run run on. | A | narrows a fallback |
| Part 3 section 3 "No new table" | Kept: `ceilingHit` is read from the HH-R78 events, no column (HH-R79). | A | as designed |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-15 | HH-R76/R77, HH-R80, HH-R74 | B | Roshan | spec commit (no PR) | Design Part 3 changes approved with the spec: vamd counts job-step tokens; `budget.hit` on the run ceiling; embedding usage gets role `embedding`. |
