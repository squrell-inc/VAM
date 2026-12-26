---
feature: models-screen
code: MS (MS1 uses MS-R1 to MS-R9)
lane: feat/models-screen
phase: MS1
title: Benchmark price file
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card in thread "Spec benchmark price file (MS1)", 2026-12-24 05:17Z, as recommended)
approved_at: 2026-12-24
spec_page: https://claude.ai/artifact/HPfiC3sTWsZsoMnEDYaZVT
design: design/models-screen.md (sections 1, 8, 9, 10; approved by Roshan 2026-12-24)
scope: https://claude.ai/artifact/WFL9A7fT5teMWGGDhqqCgH
tracker: this file
depends_on: BB4 (spec/features/bench-baseline/4-fair-scoring-and-token-pass.md, built on feat/bench-baseline, not on main yet)
new_routes: []
changed_routes: []
new_dependencies: []
locked_decisions_relied_on:
  - Model prices come only from records, not from VAM's code (Roshan, 2026-12-24).
  - The published cost is the maker's list price, never the gateway's charge (Roshan, 2026-10-27).
  - Committed cards, results and findings notes are never edited (BB-R49).
  - Paid runs need Roshan's word.
---

# MS1: Benchmark price file

## Intent

The benchmark takes every real model's price from its own file, `bench/prices.json`, in every mode.
Today only slice runs read it, for the four Token Pass models; all other costs come from vamd or
`catalog.rs`. MS2 sets those code prices to 0, and the benchmark would then refuse or misprice models.

It goes past the design's wording in two places. The design names Claude and GPT prices; the file also
takes GLM-5, Qwen 3.6 and DeepSeek V4 Pro, because MS2 zeroes those too. The design says "same file
format"; the file gets one optional field, `cacheWrite`, because Claude charges for cache writes.

## Out of scope

- Price changes in `catalog.rs` or vamd (MS2), the app (MS3), paid runs, edits to committed cards or
  results, and refreshing the prices automatically.
- Price tiers: Haiku 5.5 costs five times as much above 100K prompt tokens. Not counted today either.
- The 1-hour cache write price. Only calls straight to Anthropic from the Mac use it, and the event does
  not tell the two kinds apart, so those runs read slightly low. `bench.yml` always goes through the
  gateway, where VAM uses only the 5-minute cache.

## Requirements

**MS-R1** WHEN the bench runner reads `bench/prices.json` THE SYSTEM SHALL find twelve models by gateway
id, in BB4's format (USD per million tokens, source link, date read). BB4's four entries stay as they
are (BB-R72); these eight are new:

| Gateway id | Input | Cached input | Cache write | Output | Source |
|---|---|---|---|---|---|
| `anthropic/claude-haiku-5.5` | 0.10 | 0.01 | 0.125 | 0.50 | V |
| `anthropic/claude-sonnet-5.5` | 2.00 | 0.10 | 2.50 | 10.00 | V |
| `anthropic/claude-opus-5.5` | 4.00 | 0.20 | 5.00 | 20.00 | V |
| `openai/gpt-4o` | 2.50 | 1.25 | - | 10.00 | V |
| `openai/gpt-4o-mini` | 0.15 | 0.075 | - | 0.60 | V |
| `zai/glm-5` | 1.00 | 0.20 | - | 3.20 | https://docs.z.ai/guides/overview/pricing, 2026-10-17 |
| `alibaba/qwen3.6-27b` | 0.60 | 0.60 | - | 3.60 | https://alibabacloud.com/help/en/model-studio/model-pricing, 2026-10-28 |
| `deepseek/deepseek-v4-pro` | 1.32 | 0.044 | - | 3.96 | https://api-docs.deepseek.com/quick_start/pricing, 2026-10-28 |

V is https://ai-gateway.vercel.sh/v1/models, read 2026-12-24. The last three are the owner-approved
prices from `catalog.rs`, moved as they are (DeepSeek at peak; Qwen lists no cache discount). Changed
against `catalog.rs`: Sonnet 5.5 cached input 0.20 to 0.10, GPT-4o 5 / 2.50 / 15 to 2.50 / 1.25 / 10
(input / cached / output), and GPT-4o mini gains a cached price. `claude-3-5-sonnet-latest` is left out
(no scenario or workflow runs it, not on Vercel's list), so the bench refuses it.
Proves: (Rust unit test: `bench.rs` `the_file_holds_the_twelve_models`)
Status: met

**MS-R2** WHEN an entry has the new optional field `cacheWrite` THE SYSTEM SHALL require it to be above 0
and charge tokens written to the cache at it; WHEN it is absent THE SYSTEM SHALL charge written tokens at
the input price.
Proves: (Rust unit tests: `bench.rs` `cache_write_must_be_above_zero`,
`written_tokens_without_a_write_price_cost_input`)
Status: met

**MS-R3** WHEN a model name is looked up THE SYSTEM SHALL take the entry with exactly that id; else, for a
name without a slash, the entry whose part after the slash is the same name, reading `.` as `-` on both
sides (`claude-haiku-5-5` is `anthropic/claude-haiku-5.5`). WHEN two entries would match one name THE
SYSTEM SHALL refuse the file as invalid.
Proves: (Rust unit tests: `bench.rs` `direct_names_find_their_entry`, `two_entries_for_one_name_are_refused`)
Status: met

**MS-R4** WHEN a trial, slice case, live entry or `--recorded` trial is costed THE SYSTEM SHALL price each
call by its own event's `modelName` at the file's prices: uncached input, cached input, written and
output tokens, added up over all its calls first and divided once. Cached tokens are capped at the
prompt, and written tokens at the rest of it. A call with `cachedTokensUnknown` SHALL pay the input
price for its whole prompt. The event's `spendMicro` SHALL no longer be
used. The result SHALL be the one cost behind rows, case lines, reports and the cap.
Proves: (Rust unit tests: `usage.rs` `each_call_is_priced_by_its_own_model`, `written_tokens_are_priced`,
`event_spend_is_ignored`, `unreported_cache_pays_full_input`; `bench_slice.rs`
`case_cost_is_the_measured_cost`; `bench_publish.rs` `recorded_numbers_follow_the_fixture`, updated)
Status: met

**MS-R5** WHEN a call on a real model reports no prompt tokens, or its model is not in the file, THE SYSTEM
SHALL mark the whole cost missing, never count it as 0; a capped run then stops, as today. The mock SHALL
keep today's behaviour: no cost in rows, and 1 micro-USD per token for the cap. In a run that mixes
both, a `mock-model` call SHALL add 0 and not make the cost missing.
Proves: (Rust unit tests: `usage.rs` `a_call_without_tokens_has_no_cost`, `an_unlisted_model_has_no_cost`,
`a_mock_call_beside_real_ones_adds_nothing`;
existing: `bench.rs` `a_missing_cost_stops_the_run_and_the_mock_counts_tokens`)
Status: met

**MS-R6** WHEN a scenario bench, slice or `--live` run names a real model, the advisor model included, that
is not in the file THE SYSTEM SHALL refuse the run before a node starts, with a message that names the
model and `bench/prices.json`. The model SHALL also still be routable by the model catalog
(`get` for `direct`, `gateway_entry` for `vercel`, as the node check does); the catalog's prices SHALL
not be looked at. So the four pass models can now run in scenario and
live benches too; the key rules of `bench.yml` (BB-R69) SHALL not change.
Proves: (Rust unit tests: `bench.rs` `a_model_outside_the_file_is_refused`,
`a_listed_model_outside_the_catalog_is_refused`, `pass_models_run_in_scenario_benches`; `live.rs`
`live_refuses_an_unpriced_advisor`; `bench_slice.rs` `slice_takes_the_same_gate`; script test: `scripts/ci/test-bench-inputs.sh`, unchanged)
Status: met

**MS-R7** WHEN a row is written for a real model THE SYSTEM SHALL set `priceSource` to
`list price, bench/prices.json, read <date>` with the entry's date; for the mock it SHALL be null.
Proves: (Rust unit test: `bench.rs` `price_source_names_the_file_and_date`)
Status: met

**MS-R8** WHEN every price in a `ModelCatalog` is 0 THE SYSTEM SHALL give the same gate answers, costs and
`priceSource` as with today's catalog. This is what lets MS2 go ahead.
Proves: (Rust unit test: `bench.rs` `zero_catalog_prices_change_nothing`, over all twelve models and both
providers)
Status: met

**MS-R9** WHEN someone reads `e2e/README.md`, `bench/baselines/README.md` or `vam-e2e run --help` THE SYSTEM
SHALL say that bench costs come from `bench/prices.json`, and that a new model needs an entry there first.
Proves: documents; checked in the wave PR review
Status: met

## Notes for the build

- **How the lanes merge.** At the start of `/build`, merge `feat/bench-baseline` into `feat/models-screen`
  (clean on 2026-12-24 at `c87bf3b`) and build MS1 there; nothing goes back. If the bench lane moves,
  merge it again. It releases to `main` first; then `main` is merged into `feat/models-screen`.
- **Why cache writes.** Without a write price, Check 1 would read 0.81 instead of 0.96 USD for Lite and
  4.72 instead of 5.72 for Beast. Events already carry `cacheCreationTokens`, and `usage.rs` sums them.
- Files: `bench/prices.json` (its `about` line too, which describes the old rule); in `crates/vam-e2e/src`: `bench.rs`, `usage.rs`, `bench_slice.rs`,
  `run_cmd.rs`, `live.rs`, `driver.rs`, `report.rs` (they pass the catalog to `measure`), `main.rs` (help);
  `crates/vam-e2e/tests/bench_publish.rs`, `usage_recorded.rs`; `e2e/README.md`, `bench/baselines/README.md`.
- Tests that state the old rule are replaced, not kept beside the new ones: `bench.rs`
  `other_models_keep_the_receipt_cost` and `no_price_anywhere_is_refused`, `usage.rs`
  `spend_from_events_wins_and_the_catalog_fills_the_gap`, the `priceSource` asserts, and the gateway-gate asserts on "no maker list price".
- Size S. Local tests and clippy, then one CI run on the wave PR. No paid run. BB4's own pending mock
  dispatch (BB-R70) is not MS1's to close.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | BB-R72 (BB4) | B | Roshan, 2026-12-24, with this spec | #503 | Models outside the file no longer keep the receipt cost. The refusal looks at the file only for a price. Each call is priced by its own model. New `cacheWrite` field. Its tests `no_price_anywhere_is_refused` and `other_models_keep_the_receipt_cost` go. |
| 2026-12-24 | BB-R67, BB-R72 (BB4) | B | Roshan, 2026-12-24, with this spec | #503 | The statement that the model list prices every model except the four no longer holds for the benchmark: the file prices all of them. |
| 2026-12-24 | HH-R143, HH-R144, HH-R146 (HH8) | B | Roshan, 2026-12-24, with this spec | #503 | The live check's gate and advisor gate also need an entry in the file. The bench cost rule it uses now takes tokens from the events and prices from the file. |
| 2026-12-24 | design/benchmark.md, "cost per success" | B | Roshan, 2026-12-24, with this spec | #503 | It says tokens are priced from the catalog; now from the file. Still the maker's list price. |
