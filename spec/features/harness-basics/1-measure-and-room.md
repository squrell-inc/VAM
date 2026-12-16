---
feature: Harness basics
code: HB
lane: harness-basics (branch fix/harness-basics)
phase: HB1
status: shipped
shipped_at: 2026-12-10
approved_by: coordinator for Roshan (owner), 2026-12-09 20:18Z, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/harness-basics.md (§2 logic items 1 and 2, §3 Data rows run_models, ModelCatalogEntry and sampling, §4 Interfaces receipt bullet, §6 row "Provider gives no cache fields", §8 HB1, §9 answers 1 and 2)
tracker: .cursor/workstreams/harness-basics.md (to be created at breakdown)
new_routes: []
locked_decisions_relied_on:
  - Harness decision 1 (switches are recorded on the receipt) and decision 3 note (no default effort without a benchmark row; design §9 answer 2)
  - Harness decision 7 (model-specific handling lives in the catalog, never in the loop)
  - Model records: harness-only fields stay in code; a record with a built-in id keeps them from the built-in entry, other operator records get defaults
  - Receipt facts are host-written; the guest cannot set them
---

# HB1: Measure and room

Notes: Anthropic `prompt_tokens` already includes cache read and cache write tokens
(`provider.rs:1434-1440`), so read ÷ prompt is a true share. To leave out the ratio only when no call
reported cache fields, vamd must tell "reported 0" from "not reported"; the design's two columns
can't. This spec adds a third counter, `cache_reported_calls` (calls that reported cache
fields), to the same `ALTER TABLE`. Recorded in Spec changes below. Rows written before the upgrade read as "not reported". Gateway and open models keep
today's 4,096 when their entry has no cap (HB-R11), so HB1 changes no non-Claude request.

## Intent

The receipt shows how much of each run's prompt came from the cache, and replies get the
model's real output room instead of 4,096 tokens. vamd adds each call's cache read and write
tokens to `run_models`; the receipt and `vam run receipt` show them with a hit ratio. Each
built-in catalog entry carries a code-only output cap (64,000 for the Claude 5.5 entries), the
guest asks for "the model's cap", and the broker fills it in.

## Out of scope

- Thinking, effort (no default is set), the system block split, cache marks, `load_skill` (HB2, HB3).
- Gateway changes beyond the cap rule in HB-R11 and HB-R12.
- Showing the cap on `GET /v1/models` or in model records; real paid model calls.

## Allowed routes

None. `GET /v1/runs/{id}/receipt` is not in `docs/api/openapi.yaml`; its shape is the receipt
document (`receipt.rs`, `docs/src/content/docs/security/run-receipt.md`), changed additively.

## Requirements

### Measure

**HB-R1.** WHEN vamd starts on an existing or fresh database, THE SYSTEM SHALL have `run_models.cache_read_tokens`, `cache_write_tokens` and `cache_reported_calls`, each `INTEGER NOT NULL DEFAULT 0`, added by `ALTER TABLE` when missing.
Unproven: schema detail; unit test `run_models_gains_cache_columns` (new).
Status: met

**HB-R2.** WHEN a served call bound to a run completes, THE SYSTEM SHALL add its cache read and cache write tokens (not negative) to that row's `cache_read_tokens` and `cache_write_tokens`, and add 1 to `cache_reported_calls` unless the provider reported no cache fields. The payload's optional fields are read as `cached_tokens.unwrap_or(0)`, `cache_creation_tokens.unwrap_or(0)` and `cached_tokens_unknown.unwrap_or(false)` (`events.rs:384-386`); the upsert in `run_facts.rs` (about line 496) adds the three columns.
Scenario: `a-run-receipt-shows-cache-read-write-and-hit-ratio` (new); unit test `run_models_sums_cache_tokens_per_call` (new)
Status: met

**HB-R3.** WHEN the receipt is built, THE SYSTEM SHALL give each `model[]` entry `cacheReadTokens` and `cacheWriteTokens` from its row, and `metering` the run's totals `cacheReadTokens` and `cacheWriteTokens`.
Scenario: `a-run-receipt-shows-cache-read-write-and-hit-ratio` (new), `a-run-without-cache-fields-has-no-hit-ratio` (new; both read 0)
Status: met

**HB-R4.** WHEN at least one call of the run reported cache fields and `metering.promptTokens` is above 0, THE SYSTEM SHALL set `metering.cacheHitPermille` to `floor(cacheReadTokens × 1000 / promptTokens)`, an integer.
Scenario: `a-run-receipt-shows-cache-read-write-and-hit-ratio` (new)
Status: met

**HB-R5.** WHEN no call of the run reported cache fields, or `promptTokens` is 0, THE SYSTEM SHALL leave `cacheHitPermille` out of `metering`.
Scenario: `a-run-without-cache-fields-has-no-hit-ratio` (new); unit test `no_hit_ratio_when_prompt_is_zero` (new)
Status: met

**HB-R6.** WHEN the receipt gains the cache fields, THE SYSTEM SHALL keep every existing receipt field, its name and its value unchanged, and receipts signed before the upgrade SHALL still verify, and a new receipt with the cache fields SHALL verify offline.
Scenario: `receipt-verifies-offline-and-fails-on-tamper` (existing), `old-receipt-still-verifies` (existing), `a-run-receipt-shows-cache-read-write-and-hit-ratio` (new; its receipt also verifies offline)
Status: met

**HB-R7.** WHEN `vam run receipt` prints a receipt whose `metering` has `cacheHitPermille`, THE SYSTEM SHALL print one cache line in the Metering section, for example `cache 82% (read 151,200 / written 12,300)` (percent = permille ÷ 10, rounded down; counts with thousands separators), and no cache line when it is absent. Printer: `crates/vam-cli/src/cmd/receipt.rs` (Metering rows, about 508-514).
Scenario: `a-run-receipt-shows-cache-read-write-and-hit-ratio` (new; asserts the line text), `a-run-without-cache-fields-has-no-hit-ratio` (new); unit test `cache_line_formats_thousands` (new)
Status: met

### Output room

**HB-R8.** THE SYSTEM SHALL give `ModelCatalogEntry` a code-only field `max_output_tokens` (u32, 0 = provider default), set to 64,000 for `claude-sonnet-5-5` and `claude-haiku-5-5` and 0 for every other built-in entry.
Unproven: catalog data; unit test `claude_5_5_entries_carry_a_64k_output_cap` (new).
Status: met

**HB-R9.** WHEN the shared list is built from model records, THE SYSTEM SHALL give a record with a built-in id the built-in entry's `max_output_tokens`, (exact id match, `ModelCatalog::from_records`, `catalog.rs:405`) and give every other record and every gateway entry 0, and leave `GET /v1/models` and the records table unchanged.
Unproven: harness-only field; unit test `operator_records_get_no_output_cap` (new). `an-operator-adds-a-model-and-members-see-it-in-the-list` (existing) still passes.
Status: met

**HB-R10.** WHEN the guest builds a model request, THE SYSTEM SHALL send `max_completion_tokens` 0, meaning "the model's cap", instead of 4096.
Unproven: guest wire detail; unit test `guest_asks_for_the_models_cap` (new).
Status: met

**HB-R11.** WHEN a request's `max_completion_tokens` is 0, THE SYSTEM SHALL use the entry's `max_output_tokens` when above 0; otherwise the Anthropic body SHALL carry today's default `max_tokens` 16,000 and the OpenAI-compatible body (gateway and open models) SHALL carry no `max_tokens`, or 16,000 once that provider and model has refused a request without it (changed by HH-R127 and HH-R128, harness-hardening 12, approved by Roshan 2026-12-15).
Unproven: provider wire; unit tests on recorded bodies `anthropic_max_tokens_comes_from_the_entry`, `openai_compatible_keeps_4096_without_a_cap` (new).
Status: met

**HB-R12.** WHEN a request's `max_completion_tokens` is above 0 (an older guest image), THE SYSTEM SHALL send the smaller of that value and the entry's `max_output_tokens` when the entry's cap is above 0, and the request's value otherwise.
Unproven: provider wire; unit test `a_guest_value_never_exceeds_the_entry_cap` (new).
Status: met

**HB-R13.** THE SYSTEM SHALL make the harness `sampling.maxOutputTokens` default 0, still fixed (not overridable) and recorded, and move `BASE_VERSION` and `OPEN_VERSION` from 0.1.0 to 0.1.1 (`harness.rs:59-61`; `open-strong` and `open-small` use `OPEN_VERSION`), since every profile built from the default changes digest. The default at `harness.rs:348`, its assertion at `:773` and the comment at `:112` change with it.
Scenario: `harness-switches-print-on-the-receipt` (existing, still passes); unit test `sampling_default_is_the_models_cap` (new)
Status: met

### Docs

**HB-R14.** WHEN HB1 ships, THE SYSTEM SHALL document the new receipt fields and the cache line in `docs/src/content/docs/security/run-receipt.md`, and the output-cap rule in `docs/src/content/docs/runtime/inference.md`.
Unproven: docs; checked by the docs build (`vam-e2e check`) and the spec review.
Status: met

## Scenarios

New, written first as `pending`, `needs: process`, mock model:

| Scenario | Proves |
|---|---|
| `a-run-receipt-shows-cache-read-write-and-hit-ratio` | HB-R2, R3, R4, R7: the mock reply reports cache read and write tokens (a new mock reply `usage` option); the receipt's `model.0` and `metering` carry them with the expected `cacheHitPermille`; `vam run receipt` prints the cache line |
| `a-run-without-cache-fields-has-no-hit-ratio` | HB-R3, R5, R7: the mock reports no cache fields; both counts are 0, `metering.cacheHitPermille` is absent, no cache line is printed |

Deliverable for wave 0 (done): the mock model gains a reply `usage` option that can report cache read and write tokens, or report no cache fields at all (today it never reports them).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-09 | HB-R1, HB-R2 | A | coordinator for Roshan | (spec approval) | Third column `cache_reported_calls` beyond design §3: two summed columns can't tell "reported 0" from "not reported" (needed by HB-R5). |
| 2026-12-09 | HB-R13 | A | coordinator for Roshan | (spec approval) | `OPEN_VERSION` bumps too: open profiles start from the default, so their digest changes. |
| 2026-12-09 | HB-R11 | A | coordinator for Roshan | (spec approval) | Gateway and open models keep 4,096 when their entry has no cap, so no non-Claude request changes. |
| 2026-12-15 | HB-R11 | B | Roshan | spec commit (no PR) | HH12: no default 4,096 on the OpenAI-compatible path; no `max_tokens`, or 16,000 once refused (HH-R127, R128). |
