---
feature: Model records
code: MR
lane: model-registry (branch feat/model-registry)
phase: MR2
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_at: 2026-12-07  # PR #333; spec review 9/9 met
approved_by: coordinator for Roshan (owner), 2026-12-07, fast-track; route approved by Roshan 2026-12-07
design: design/model-registry.md (§3 Data, run_models columns; §4 Interfaces, model-usage row and CLI; §5; §6 last row; §8 MR2; §9 answer 3)
tracker: .cursor/workstreams/model-registry.md
new_routes:
  - GET /v1/node/model-usage
locked_decisions_relied_on:
  - Usage counts by the run's start day, UTC; calls not bound to a run are left out (design §9 answer 3)
  - Node-wide usage is read with `brokers:admin` only (design §5)
  - MR1 shared list and session snapshot (spec 1, MR-R5, MR-R6)
---

# MR2: Usage and cost

Notes: `runs` has no start time column, so a usage row's day is its `first_at` (the run's first
call to that model), which is the run's start day for all but runs that switch model after
midnight. Cost is the broker's existing per-call estimate (`spend_micro`, priced from the
session's snapshot of the shared list).

## Intent

Every served call saves its cost and the id of the record that priced it, next to the token
counts already in `run_models`. Operators read totals by provider or by model for a date range
with `GET /v1/node/model-usage` or `vam node usage`. The memory lane can later add its own
usage rows through the same store call.

## Out of scope

- An app usage screen; price history; backfilling cost for rows written before the upgrade.
- Per-user or per-agent breakdowns; calls not bound to a run.
- Calling embedding APIs (memory lane).

## Allowed routes

`GET /v1/node/model-usage` (`brokers:admin`). Shape in `docs/api/openapi.yaml`, messages in
`proto/vam/v1/orchestrator.proto`. No other route; no guest or broker protocol change.

## Requirements

Prices changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`): under MR-R24 and MR-R29 a record with input and output price 0
prices nothing (MS-R14).

**MR-R23.** WHEN vamd starts on an existing database, THE SYSTEM SHALL add `run_models.cost_micro INTEGER NOT NULL DEFAULT 0` and `run_models.model_id TEXT NOT NULL DEFAULT ''`, so earlier rows read as unpriced.
Unproven: schema detail; unit test `run_models_gains_cost_and_model_id` (new).
Status: met

**MR-R24.** WHEN a served call bound to a run completes, THE SYSTEM SHALL add the call's cost (`spend_micro`, not negative) to the row's `cost_micro` and set `model_id` to the id of the record that priced it (the maker's record for a gateway id; empty when no record priced it).
Scenario: `an-operator-sees-cost-by-model-after-a-run` (new)
Status: met

**MR-R25.** THE SYSTEM SHALL expose one store call that records usage (run id, model id, model, provider, endpoint host, prompt tokens, completion tokens, cost), used by the broker callback and open to other host-side writers.
Unproven: structural; unit test `any_host_writer_records_usage_through_one_call` (new).
Status: met

**MR-R26.** WHEN a `brokers:admin` caller reads `GET /v1/node/model-usage?from=&to=&by=`, THE SYSTEM SHALL return `{from, to, by, rows:[{provider, modelId, model, calls, promptTokens, completionTokens, costMicro}], totals:{calls, promptTokens, completionTokens, costMicro}, unpricedCalls}` summing rows whose `first_at` falls on the UTC days from `from` to `to` inclusive; `by=provider` groups by provider (model fields empty), `by=model` by provider, model id and model; rows sorted by cost, highest first.
Scenario: `an-operator-sees-cost-by-model-after-a-run` (new)
Contract: openapi `GET /v1/node/model-usage` (`GetNodeModelUsageResponse`)
Status: met

**MR-R27.** WHEN `from`, `to` or `by` are left out, THE SYSTEM SHALL use the last 30 UTC days ending today and `by=provider`.
Scenario: `an-operator-sees-cost-by-provider-for-a-date-range` (new)
Status: met

**MR-R28.** WHEN a date is not `YYYY-MM-DD`, `from` is after `to`, the range is over 366 days, or `by` is not `provider` or `model`, THE SYSTEM SHALL answer 400 naming the field.
Scenario: `an-operator-sees-cost-by-provider-for-a-date-range` (new)
Contract: openapi `GET /v1/node/model-usage` (400)
Status: met

**MR-R29.** WHEN a summed row has calls but its cost is 0 and it has no model id, THE SYSTEM SHALL count those calls in `unpricedCalls`.
Unproven: unit test `unpriced_rows_are_counted` (new).
Status: met

**MR-R30.** WHEN the caller lacks `brokers:admin`, THE SYSTEM SHALL answer 403 and reveal no usage.
Scenario: `an-operator-sees-cost-by-provider-for-a-date-range` (new)
Contract: openapi `GET /v1/node/model-usage` (403)
Status: met

**MR-R31.** WHEN an operator runs `vam node usage [--by provider|model] [--from YYYY-MM-DD] [--to YYYY-MM-DD]`, THE SYSTEM SHALL print one line per row (provider, and model when by model, calls, tokens, cost in dollars) and a total line, or the route's error with a nonzero exit.
Scenario: `an-operator-sees-cost-by-model-after-a-run` (new)
Status: met

## Scenarios

New, written first as `pending`, `needs: process`, mock model:

| Scenario | Proves |
|---|---|
| `an-operator-sees-cost-by-model-after-a-run` | MR-R24, R26, R31: the operator prices `mock-model` with a PUT, a member chats, `by=model` shows `mock-model` with `modelId`, calls, tokens and a cost above 0; `vam node usage --by model` prints it |
| `an-operator-sees-cost-by-provider-for-a-date-range` | MR-R27, R28, R30: defaults answer `by: provider`; a bad date, `from` after `to` and `by=user` are 400; a member gets 403 |
