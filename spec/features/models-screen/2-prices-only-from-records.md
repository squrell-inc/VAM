---
feature: models-screen
code: MS (MS1 used MS-R1 to MS-R9; MS2 uses MS-R10 to MS-R25 and MS-R50)
lane: feat/models-screen
phase: MS2
title: Prices only from records
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card in thread "Spec prices only from records (MS2)", 2026-12-24 06:30Z, as recommended)
approved_at: 2026-12-24
spec_page: https://claude.ai/artifact/YLwgLG2NE2jiijubS5JrNP
design: design/models-screen.md (sections 2, 4 to 9 and 11; approved by Roshan 2026-12-24)
scope: https://claude.ai/artifact/WFL9A7fT5teMWGGDhqqCgH
tracker: this file
depends_on: MS1 (spec/features/models-screen/1-benchmark-price-file.md, verified, #503)
new_routes: []
changed_routes:
  - GET /v1/models (field `prices.cacheWriteLongMicro`)
  - PUT /v1/node/models/{id} (field `prices.cacheWriteLongMicro`, request and response)
  - GET /v1/node/allowed-models (field `runCostLimitMicro`)
  - PUT /v1/node/allowed-models (field `runCostLimitMicro`, request and response)
new_dependencies: []
locked_decisions_relied_on:
  - Model prices come only from records, not from VAM's code (Roshan, 2026-12-24).
  - A Vercel model with its own record without a price is unpriced, no fall-back (design question 3).
  - The answer that crosses the money limit finishes, the next call is refused (design question 1).
  - Model-specific handling lives in the catalog, never in the loop (agent-runtime decision 7).
  - A session keeps the snapshot of the model list it started with (MR-R6).
  - The token ceilings of HH7 stay as they are.
---

# MS2: Prices only from records

## Intent

VAM takes every price from the model records in its database; its code holds none. The model's own record
sets the price, else its maker's record, else the call is unpriced. The hidden 0.50 USD limit per run becomes
a setting, 5 USD by default, and a run that reaches it stops with a clear message.

## Out of scope

- The app screen (MS3). Bench costs, which come from `bench/prices.json` (MS1). Paid runs.
- Price tiers, price history, filling in prices on a server.
- The token ceilings, the allowed list rules, and who may read settings. Who may change them: MS-R50.
- Counting memory embedding calls toward the money limit. They are not counted today either.
- A command-line way to set the money limit.

## Requirements

### Prices

**MS-R10** WHEN VAM's built-in model list is read THE SYSTEM SHALL hold no price: all five prices of every
entry are 0. Names, endpoints, context sizes, types, output caps and thinking settings stay.
Proves: (Rust unit test: `catalog.rs` `no_built_in_entry_has_a_price`)
Status: met

**MS-R11** WHEN vamd starts THE SYSTEM SHALL refresh its built-in rows as today but leave the price columns
of a row that already exists untouched, and SHALL insert a new row with prices 0. So a server keeps the prices
it has after the update, and a fresh server starts unpriced.
Proves: (Rust unit tests: `model_records.rs` `a_restart_keeps_the_prices_in_the_database`,
`a_fresh_node_starts_unpriced`)
Status: met

**MS-R12** WHEN a call is priced THE SYSTEM SHALL use the record whose `modelName` is exactly the call's
model name; else, for a gateway name, the maker's record, matched as today (`anthropic/claude-haiku-5.5`
uses `claude-haiku-5-5`); else the call is unpriced. WHEN an own and a built-in record have the same `modelName`
THE SYSTEM SHALL use the own one, also when their ids differ. The rule is the same for Vercel and OpenRouter,
and the same function gives the cost, the `modelId` in usage and the outcomes (MS-R15).
Proves: (Rust unit tests: `catalog.rs` `the_exact_record_prices_a_vercel_call`,
`a_name_without_a_record_uses_the_makers_price`, `an_openrouter_name_uses_the_makers_price_and_keeps_its_route`,
`usage_names_the_record_that_priced_the_call`; `model_records.rs`
`an_own_record_beats_a_built_in_one_with_the_same_name`)
Status: met

**MS-R13** WHEN a call goes to Vercel and a record has its exact name THE SYSTEM SHALL take the context size,
types and support flags from that record, and the thinking settings and harness profile from the maker's entry
in the code, whatever provider the record names. The record SHALL not change the route: `openai/gpt-4o-mini`,
seeded for OpenRouter, still goes to Vercel when the host chose Vercel. This holds for every role.
Proves: (Rust unit tests: `catalog.rs` `an_own_vercel_record_keeps_the_makers_thinking_settings`,
`a_record_of_another_provider_does_not_move_a_vercel_call`)
Status: met

**MS-R14** WHEN the chosen record's input and output prices are both 0 THE SYSTEM SHALL treat the call as
unpriced, whatever its cache prices are, and SHALL not look at the maker's record: cost 0, no record id on the
usage row, and the call counted in `unpricedCalls` of the receipt and of `GET /v1/node/model-usage`. This
holds for every role: main, job, helper, advisor, judge, reader and embedding. The field names and the
counting per usage row (MR-R29, HH-R82) stay.
Proves: a-run-on-a-model-without-a-price-counts-its-calls-as-unpriced (new); a-run-receipt-shows-its-cost
(existing, unchanged); (Rust unit tests: `catalog.rs` `a_record_without_a_price_prices_nothing`, which includes
`openai/gpt-4o` on Vercel beside a priced `gpt-4o`;
`memory_embedding.rs` `an_embedding_record_without_a_price_is_unpriced`)
Status: met

**MS-R15** WHEN the outcomes of an agent version are read THE SYSTEM SHALL work out
`costPerSuccessMicroUsd` as today, on each read from the receipts' tokens, with the prices the records hold
at that moment, chosen by MS-R12 and MS-R14; a model without a price SHALL be named in `costMissing`.
`priceSource` SHALL read `model records` instead of naming a list price. No field is added or removed.
Proves: agent-version-stats-sum-its-receipts (existing, unchanged); (Rust unit test: `outcomes.rs`
`cost_is_priced_from_the_records_and_absent_when_any_model_is_unpriced`, with an own Vercel record)
Contract: openapi `GET /v1/agents/{urn}/outcomes` (description), `outcomes.proto` (comment)
Status: met

### Long cache price

**MS-R16** WHEN `prices.cacheWriteLongMicro` is sent on `PUT /v1/node/models/{id}` THE SYSTEM SHALL save it in
the new column `price_cache_write_long_micro` and show it on `GET /v1/models`. Its range is that of the other
prices (0 to 10,000,000,000); anything else is a 400 that names the field and saves nothing. Left out means 0,
like the other prices. A change to it is named in the audit event. Existing rows get 0.
Proves: an-operator-adds-a-model-and-members-see-it-in-the-list,
a-bad-model-record-is-refused-and-nothing-is-saved (both existing, extended); (Rust unit test:
`model_records.rs` `rows_from_before_get_no_long_cache_price`,
`a_left_out_long_cache_price_is_zero`, `a_long_cache_price_change_is_audited`)
Contract: openapi `ModelPrices`; proto `ModelPrices.cache_write_long_micro = 5`
Status: met

**MS-R17** WHEN a call writes to the one-hour cache THE SYSTEM SHALL charge those tokens at the record's long
cache price; WHEN that is 0, at its cache write price; WHEN that is 0 too, at its input price.
Proves: (Rust unit test: `catalog.rs` `one_hour_writes_cost_the_records_long_price_or_the_normal_one`)
Status: met

**MS-R18** WHEN an operator runs `vam node models add` or `set` with `--price-cache-write-long <dollars>` THE SYSTEM
SHALL send it as `cacheWriteLongMicro`; WHEN `set`, `disable` or `enable` runs without it THE SYSTEM SHALL
keep the stored value.
Proves: an-operator-manages-models-from-the-cli (existing, extended); (Rust unit test: `vam-cli` `node.rs`
`the_long_cache_price_is_sent_and_kept`)
Status: met

### Money limit per run

**MS-R19** WHEN a caller with `node:read` reads `GET /v1/node/allowed-models` THE SYSTEM SHALL always include
`runCostLimitMicro`: the limit that applies to a new session, so 5000000 when the setting is empty or out of
range, and 0 for no limit.
Proves: an-operator-sets-the-money-limit-per-run (new)
Contract: openapi `GetOperatorAllowedModelsResponse`; proto field 6, `optional`, always set
Status: met

**MS-R20** WHEN a caller allowed by MS-R50 sends `runCostLimitMicro` on `PUT /v1/node/allowed-models` THE SYSTEM
SHALL accept 0 (no limit) or 10,000 to 10,000,000,000 ($0.01 to $10,000), save it in
`node_operator_settings.run_cost_limit_micro` together with the rest of the request, and answer with the
stored value. Any other value is a 400 that names the field and saves nothing of the request. Left out means
no change. Other callers get a 403, as today, and no agent tool reads or changes the limit.
Proves: an-operator-sets-the-money-limit-per-run (new)
Contract: openapi and proto `PutOperatorAllowedModelsRequest`, `PutOperatorAllowedModelsResponse` (field 5 in
both)
Status: met

**MS-R50** WHEN a caller with `users:admin` (an organization admin) or `brokers:admin` (the operator) sends `PUT` or
`DELETE /v1/node/models/{id}`, or `PUT /v1/node/allowed-models` with only `models`, `defaultModel` and
`runCostLimitMicro`, THE SYSTEM SHALL do it; WHEN the last one carries `defaultGateway` or `documentReaderModel`,
also an empty one, THE SYSTEM SHALL need `brokers:admin`, else answer 403 and save nothing. Every other node
setting and `GET /v1/node/model-usage` stay with `brokers:admin`.
Proves: an-organization-admin-manages-models-and-the-money-limit (new); (Rust tests: `allowed_models_tests.rs`
`an_org_admin_sets_models_and_the_limit_but_no_other_node_setting`, `model_records_tests.rs`
`an_org_admin_changes_model_records_but_not_reads_node_usage`)
Contract: openapi `PUT /v1/node/allowed-models`, `PUT` and `DELETE /v1/node/models/{id}`
Status: met

**MS-R21** WHEN a session starts THE SYSTEM SHALL give its run this money limit:

| The run's `maxFinancialBudget` | Limit |
|---|---|
| not set | The node setting. 0 means none. 5 USD when it is empty, can't be read or is out of range |
| set | The run's own amount alone, higher or lower than the setting, also with "No limit". 0 lets no call through |

The second row is today's behaviour. Every run counts alone: a background run still copies its parent's own
amount, and a run started by delegation gets the node setting. A session with no run gets the node setting.
The two hard-coded 0.50 USD values go: `brokers.rs` and `outside_action_confirm.rs` SHALL both take the limit
from one function.
Proves: (Rust unit tests: `allowed_models.rs` `the_run_cost_limit_falls_back_to_five_dollars`,
`a_runs_own_budget_replaces_the_node_limit`, `a_delegated_run_gets_the_node_limit`)
Status: met

**MS-R22** WHEN an answer takes the run's cost to or over its limit THE SYSTEM SHALL let it finish, charge it
and record it on the run's usage and receipt like any other call; WHEN the run then makes its next model
call, of any role but embedding, THE SYSTEM SHALL refuse it before a provider is called. So a run whose last
answer crosses the limit still succeeds. An unpriced call adds nothing.
Proves: a-run-stops-at-its-money-limit (new); (Rust unit tests: `budget.rs`
`the_call_that_crosses_the_limit_is_kept_and_the_next_is_refused`, `no_limit_never_refuses`)
Status: met

**MS-R23** WHEN a call is refused at the money limit THE SYSTEM SHALL end the run `FAILED` with the error
`Stopped: this run reached its money limit of $5.00.` (the run's real limit, two decimals, up to six when it
needs them; the currency code instead of `$` for an own budget not in USD), without `inference failed:` in
front, also inside a job step. A refused document reader, advisor or judge call keeps its own handling
(JA-R33, JA-R19, JA-R27): the run goes on, and only a later refused main or job call stops it. A refused judge
at the end lets the run finish as if there were no judge. The run's one `budget.hit` notification
stays. An older guest still stops, with the old prefix in front.
Proves: a-run-stops-at-its-money-limit (new); (Rust unit tests: `vam-spec` `spend_limit.rs`
`the_money_limit_message_names_the_amount`; `vam-runtime` `agent.rs`
`a_money_limit_refusal_stops_the_run_with_its_own_text_even_in_a_job_step`)
Status: met

**MS-R24** WHEN a price or the limit changes while a session runs THE SYSTEM SHALL keep using the session's
copy; WHEN the run resumes on a new session (after a pause, a crash or a restart) THE SYSTEM SHALL take the
prices and limit of that moment, and count from the cost of all the run's recorded calls so far, embeddings
left out, also those after its last tool call (today those are lost). A decision within the keep-warm window
continues the same session, so it keeps its copy.
Proves: a-resumed-run-takes-the-new-money-limit (new); (Rust unit tests: `workflow.rs`
`a_resumed_run_counts_calls_made_after_its_last_tool`; `model_records.rs`
`a_running_session_keeps_its_snapshot`, existing, its price assert changed)
Status: met

### Docs

**MS-R25** WHEN someone reads the docs on inference, catalog, API, receipts, run spec and telemetry cost, or
the openapi and proto comments THE SYSTEM SHALL say that prices come from the model records, how a price is
chosen, what is unpriced, and what the money limit and a run's own budget do; none of them SHALL say that the
code or the maker's list sets a price. The run spec examples SHALL name the budget field `microAmount`, not
`micros`.
Proves: documents; checked in the wave PR review and by the docs lint
Status: met

## New and changed scenarios

All `needs: process`, mock model, written first as `pending`. The money ones price `mock-model` at 1 USD per
million input tokens and 0 for output, and the first reply reports 20,000 prompt tokens, so it costs 0.02 USD.

| Scenario | What it shows |
|---|---|
| `a-run-stops-at-its-money-limit` (new) | Limit 10000. The first reply is a tool call, and the tool runs. The next call is refused: `run: failed`, the message with `$0.01`, receipt `model.0.calls: 1` and `metering.costMicro: 20000`, one `budget.hit` |
| `an-operator-sets-the-money-limit-per-run` (new) | Reads 5000000 at first. Saves 2500000; a PUT without the field keeps it; 0 is saved. -1, 9999 and 10000000001 are 400 naming the field, and the model list sent with them is not saved. A member reads it, but gets a 403 on PUT |
| `a-resumed-run-takes-the-new-money-limit` (new) | A run parks on an approval, vamd restarts, the limit goes from 5 USD to 10000, Approve: the tool runs, the next call is refused |
| `a-run-on-a-model-without-a-price-counts-its-calls-as-unpriced` (new) | `mock-model` saved with prices 0: receipt `metering.costMicro: 0`, `metering.unpricedCalls: 1` |
| `an-operator-adds-a-model-and-members-see-it-in-the-list` (extended) | The long cache price is saved and listed |
| `a-bad-model-record-is-refused-and-nothing-is-saved` (extended) | A long cache price over the maximum is a 400 |
| `an-operator-manages-models-from-the-cli` (extended) | `add` with `--price-cache-write-long`, then the list route shows it |

The price choice between a Vercel record and its maker is proven by unit tests: a process node serves its
main calls with `mock-model` only.

## Notes for the build

- **Simplest shape.** Put the maker's thinking settings and profile on in one place, when a call is routed to
  Vercel, not per record. Then `resolve`, `pricing_record_id`, `list_price_entry` and the lookups by name all read the
  exact record first and fall back to `gateway_entry`. `cost_micro` returns 0 for an unpriced entry.
- **Seed.** `write_row` serves both the seed and the operator, so the seed needs its own update list without
  prices. `effective_rows` sorts own rows before built-in ones when a `modelName` clashes; look up the code
  entry by name when the id does not match. The 400 for a clashing `modelName` stays.
- **Resume.** `run_metering.spend_micro` is written only at tool checks (`security.rs`); take the higher of
  it and the sum of the run's `run_models` cost without role `embedding` as the starting cost.
- **Limit.** `SessionBudget::new(None)` already means no limit. `record_exchange` stops returning
  `BudgetExceeded`; `check_preflight` stays the only refusal. The message text and its prefix
  `run_money_limit:` go beside the token texts in `vam-spec/src/spend_limit.rs`. The guest changes, so the
  release needs a new guest build.
- Files: `vam-inference/src` `catalog.rs`, `budget.rs`, `broker.rs`, `error.rs`; `vam-orchestrator/src`
  `model_records.rs`, `allowed_models.rs`, `api/models.rs`, `api/allowed_models.rs`, `brokers.rs`,
  `outside_action_confirm.rs`, `outcomes.rs`, `memory_embedding.rs`; `vam-spec/src/spend_limit.rs`;
  `vam-runtime/src/agent.rs`; `vam-cli/src/cmd/node.rs`; `orchestrator.proto`, `outcomes.proto`,
  `docs/api/openapi.yaml`, the generated types in `sdk/typescript`.
- Scenario runner: `engine.rs` also puts the limit back to 5000000 after a scenario that changed the node's
  model settings.
- Docs: `runtime/inference.md` (its `proves` list names a test that goes), `orchestrator/api.md` and
  `catalog.md`, `security/run-receipt.md`, `authoring/run-spec.md`, `reference/agent-cheat-sheet.md`,
  `telemetry/overview.md`.
- Tests that state the old rule are replaced, not kept beside the new ones. In `catalog.rs`:
  `vercel_gateway_prices_at_the_makers_list_price`, `opus_5_5_gateway_id_prices_at_the_opus_list_price`,
  `the_pricing_record_is_the_makers_for_a_gateway_id`, `gateway_ids_price_from_the_effective_record`,
  `the_real_open_model_entries_price_their_gateway_ids_at_the_maker`, `list_price_rule_vectors`. In
  `model_records.rs`: `seed_writes_builtin_rows_and_keeps_operator_rows`,
  `builtin_ids_and_fields_follow_the_catalog`, and every assert on a code price there (the delete that restores
  a built-in too). In `outcomes.rs`: `cost_is_priced_at_the_makers_list_price_...`.
- Tests that only borrow a code price get a priced fixture: cache and cost tests in `catalog.rs`
  (`operator_override_keeps_builtin_harness_fields`, `claude_5_5_models_are_in_the_catalog_...` too) and
  `budget.rs`, the reader test in `broker.rs`, `cost_lineage_attestation_test.rs`. `bench.rs`
  `zero_catalog_prices_change_nothing` (MS-R8) compares with a priced list, or it proves nothing any more.
- Size M. Local tests and clippy, then CI on the wave PRs with the scenarios above. No paid run.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | MR-R1, MR-R2 | B | Roshan, 2026-12-24, with this spec | - | The seed no longer refreshes or copies prices. A new row starts at 0. |
| 2026-12-24 | MR-R3 | B | Roshan, 2026-12-24, with this spec | - | An own record also wins over a built-in one with the same `modelName` under another id. |
| 2026-12-24 | MR-R4, MR-R21 | B | Roshan, 2026-12-24, with this spec | - | A gateway name is priced from its own record first, else from its maker's, on OpenRouter too. The long cache price comes from the record. A Vercel record gets its maker's thinking settings. |
| 2026-12-24 | MR-R7, MR-R11, MR-R12, MR-R15, MR-R22 | B | Roshan, 2026-12-24, with this spec | - | New field `prices.cacheWriteLongMicro`, its check, its audit name and its flag. |
| 2026-12-24 | MR-R24, MR-R29, HH-R82 | B | Roshan, 2026-12-24, with this spec | - | A record without a price prices nothing: no record id, and the call counts as unpriced. |
| 2026-12-24 | MEB-R17 (M9) | B | Roshan, 2026-12-24, with this spec | - | The same for an embedding record without a price. |
| 2026-12-24 | Run receipt decision 10, cost per success (`.cursor/workstreams/run-receipt.md`) | B | Roshan, 2026-12-24, with this spec | - | Priced from the records, not from the maker's price in the code. `priceSource` text changes. |
| 2026-12-24 | Money limit (no shipped requirement): `brokers.rs`, `budget.rs` | B | Roshan, 2026-12-24, with this spec | - | 0.50 USD becomes the setting, 5 USD by default. The crossing answer is kept. New stop text. A run's own budget may be higher than the setting (his choice). |
| 2026-12-24 | design/models-screen.md section 5, flag name | B | Roshan, 2026-12-24, with this spec | - | `--price-cache-write-long` instead of `--cache-write-long`, like the four other price flags. |
| 2026-12-24 | design/models-screen.md section 7, pause and resume | B | Roshan, 2026-12-24, with this spec | - | An answer within the keep-warm window continues the same session, so it keeps the old price and limit. |
| 2026-12-24 | HH7 out of scope, "a money ceiling" | A | Roshan, 2026-12-24, with this spec | - | Points here. A run's own `maxFinancialBudget` keeps working as HH7 says, except for the kept answer and the stop text. |
| 2026-12-24 | JA-R34 | A | Roshan, 2026-12-24, with this spec | - | "The reader's record" is chosen by MS-R12. No change for a reader, which always has a record. |
| 2026-12-24 | BB-R67 and BB4's note that the model list holds the price | A | Roshan, 2026-12-24, with this spec | - | Already replaced for the benchmark by MS1. Now true for all of VAM. |
| 2026-12-24 | design/model-registry.md sections 2, 3, 4, 6; design/long-work.md, money row | A | Roshan, 2026-12-24, with this spec | - | One line each that points here. |
| 2026-12-24 | MS-R20, MS-R50, MR-R11, MR-R14, MR-R16; design/models-screen.md section 6 | B | Roshan, 2026-12-24 09:27Z, decision card in thread "Build the Models screen in the app (MS3)" | - | Organization admins may change models, the default model and the money limit. "Who may change settings" was out of scope before. |
