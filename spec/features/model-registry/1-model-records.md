---
feature: Model records
code: MR
lane: model-registry (branch feat/model-registry)
phase: MR1
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_at: 2026-12-07  # waves #324, #327, #331; spec reviews 22/22 met
approved_by: coordinator for Roshan (owner), 2026-12-07, fast-track; routes approved by Roshan 2026-12-07
design: design/model-registry.md (§2 How it works, §3 Data, §4 Interfaces, §5 Safety, §6 Failure paths, §8 MR1, §9 answers 1, 2 and 4)
tracker: .cursor/workstreams/model-registry.md (to be created at breakdown)
new_routes:
  - GET /v1/models
  - PUT /v1/node/models/{id}
  - DELETE /v1/node/models/{id}
locked_decisions_relied_on:
  - The allowlist and default model stay name-based; GET/PUT /v1/node/allowed-models unchanged (scope Part 2, Roshan 2026-12-07)
  - Runs keep naming models by name; no model id on the wire (scope question 2)
  - Secrets stay on the host; the guest never sees provider keys
  - No new egress: operator rows use the provider's fixed endpoint and secret name (design §9 answer 1)
  - Model-specific handling lives in the catalog, never in the loop (agent-runtime locked decision 7)
---

# MR1: Model records

Notes: refusals at run start use the same error as an off-allowlist model today
(`InvalidContract`, `allowed_models.rs:535`), with a message that names the model; the design's
"`failed_precondition`" is read as "the existing refusal". An invalid operator row is reported
in the log only; a node-status field is left for later. Seeded records list `text` as their only
input and output modality: vision is out of scope, so no badge claims image input yet.

## Intent

Models become stored records. vamd seeds a `models` table from the built-in list on every
start, operators add, override, disable and remove records without a release, and every part
of vamd reads one shared list built from the table. Members and the app read the records with
`GET /v1/models`. Usage and cost are MR2; the app picker is MR3.

## Out of scope

- `cost_micro` and `model_id` on `run_models`, `GET /v1/node/model-usage`, `vam node usage` (MR2).
- Any Squrell App change (MR3).
- Custom endpoints or secret names for operator rows; calling an embedding API; seeding an
  embedding model; image generation (Part 3).
- Price history, provider sync, a node-status field for skipped rows.
- Any change to the allowlist, default model or default gateway routes.

## Allowed routes

`GET /v1/models` (`node:read`), `PUT /v1/node/models/{id}` and `DELETE /v1/node/models/{id}`
(`users:admin` or `brokers:admin`, `Idempotency-Key` required). Shapes in `docs/api/openapi.yaml`, messages in
`proto/vam/v1/orchestrator.proto`. No other route, and no guest or broker protocol change.

## Requirements

Prices changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`): MR-R1 to MR-R4, MR-R7, MR-R11, MR-R12, MR-R15, MR-R21 and MR-R22
read with MS-R10 to MS-R18.

### Table and seed

**MR-R1.** WHEN vamd starts, THE SYSTEM SHALL create the `models` table if missing and, in one transaction, write every built-in catalog entry as a `source: builtin` row (insert or refresh its values, and remove built-in rows the release no longer ships) without reading or changing any `source: operator` row.
Unproven: schema and seed detail; unit test `seed_writes_builtin_rows_and_keeps_operator_rows` (new) in the models store module.
Status: met

**MR-R2.** WHEN a built-in entry is seeded, THE SYSTEM SHALL give it the id of its model name with each `/` written as `--`, `displayName` equal to the model name, input and output modalities `["text"]`, `embeddingDimensions` 0 and `enabled` true, with prices, context window and support flags copied from the entry.
Unproven: seed mapping; unit test `builtin_ids_and_fields_follow_the_catalog` (new).
Status: met

**MR-R3.** WHEN an operator row and a built-in row share an id, THE SYSTEM SHALL use the operator row in the shared list; WHEN an operator row no longer validates (MR-R11) at start, THE SYSTEM SHALL skip it with a warning in the log and use the built-in row with that id, if any.
Scenario: `operator-model-rows-survive-a-restart` (new)
Status: met

**MR-R4.** WHEN the shared list is built, THE SYSTEM SHALL keep harness-only fields (adapter, profile, cache mode, retention, long-cache write price) from the built-in entry with the same id, give an operator-only row the provider defaults (`default_cache_mode`), and keep pricing gateway ids from the maker's record as today.
Unproven: unit tests `operator_override_keeps_builtin_harness_fields` and `gateway_ids_price_from_the_effective_record` (new).
Status: met

### One shared list

**MR-R5.** WHEN run start, allowed models, outcomes, run context or a session broker need the model list, THE SYSTEM SHALL read vamd's one shared list instead of building its own copy, and rebuild that list after every successful PUT or DELETE.
Unproven: structural; CI grep check that `ModelCatalog::new()` appears in no non-test code of `vam-orchestrator`, plus unit test `put_rebuilds_the_shared_list` (new).
Status: met

**MR-R6.** WHEN a session starts, THE SYSTEM SHALL give its broker a snapshot of the shared list, so a record changed while the session runs takes effect only for sessions that start later.
Unproven: unit test `a_running_session_keeps_its_snapshot` (new).
Status: met

### Reading `GET /v1/models`

**MR-R7.** WHEN a caller with `node:read` reads `GET /v1/models`, THE SYSTEM SHALL return every effective record sorted by id with `id, provider, modelName, displayName, inputModalities, outputModalities, contextWindow, embeddingDimensions, supportsTools, supportsStructuredOutput, prices {inputMicro, outputMicro, cacheReadMicro, cacheWriteMicro}, enabled, allowed, source`, and no endpoint or secret name.
Scenario: `an-operator-adds-a-model-and-members-see-it-in-the-list` (new)
Contract: openapi `GET /v1/models` (`ListModelsResponse`, `ModelRecord`)
Status: met

**MR-R8.** WHEN a record is returned, THE SYSTEM SHALL set `allowed` true only if the record is enabled and the allowlist is empty or names its `modelName`.
Scenario: `an-operator-adds-a-model-and-members-see-it-in-the-list` (new)
Contract: openapi `ModelRecord.allowed`
Status: met

**MR-R9.** WHEN the request carries `?output=<modality>`, THE SYSTEM SHALL return only records whose output modalities include it; WHEN the modality is not one of `text image audio video embedding`, THE SYSTEM SHALL answer 400.
Scenario: `models-can-be-listed-by-what-they-make` (new)
Contract: openapi `GET /v1/models` (`output` query)
Status: met

**MR-R10.** WHEN the caller has no credentials or lacks `node:read`, THE SYSTEM SHALL answer 401 or 403 as other `node:read` routes do.
Unproven: route auth matches `GET /v1/node/allowed-models`; unit test `list_models_requires_node_read` (new).
Status: met

### Writing `PUT /v1/node/models/{id}`

**MR-R11.** WHEN a caller allowed by MS-R50 sends a PUT, THE SYSTEM SHALL refuse with 400 and save nothing if: the id does not match `[a-z0-9][a-z0-9._-]{0,63}`; the provider is not `anthropic`, `openai`, `openrouter` or `vercel` (`mock` only on a node in scripted mock mode, as the allowlist does); a modality is unknown, input lists `embedding`, or output is empty; a price is negative or above 10,000,000,000 micro-USD per million tokens; `contextWindow` is negative; `embeddingDimensions` is not above 0 for a record that makes `embedding`, or not 0 for one that doesn't; a text field is empty (`modelName`) or over 256 characters; `modelName` belongs to another effective record; or the node would hold more than 500 records. The message names the reason.
Scenario: `a-bad-model-record-is-refused-and-nothing-is-saved` (new)
Contract: openapi `PUT /v1/node/models/{id}` (400)
Status: met

**MR-R12.** WHEN a valid PUT names a new id, THE SYSTEM SHALL save it as `source: operator`, set its endpoint and secret name from the provider's built-in values, and answer 200 with the record as `GET /v1/models` shows it.
Scenario: `an-operator-adds-a-model-and-members-see-it-in-the-list` (new)
Contract: openapi `PUT /v1/node/models/{id}` (`PutNodeModelRequest`, `ModelRecord`)
Status: met

**MR-R13.** WHEN a valid PUT names a built-in id, THE SYSTEM SHALL save an operator row that overrides it, and `GET /v1/models` SHALL show the operator values with `source: operator`.
Scenario: `an-operator-overrides-a-built-in-model-and-removing-it-restores-the-built-in` (new)
Contract: openapi `PUT /v1/node/models/{id}`
Status: met

**MR-R14.** WHEN a PUT has no `Idempotency-Key`, or the caller lacks both `users:admin` and `brokers:admin` (MS-R50), THE SYSTEM SHALL refuse it (400 or 403, as `PUT /v1/node/allowed-models` does) and save nothing.
Scenario: `a-member-cannot-change-model-records` (new)
Contract: openapi `PUT /v1/node/models/{id}` (403)
Status: met

**MR-R15.** WHEN a PUT or DELETE succeeds, THE SYSTEM SHALL write an audit event naming the operator, the id, the action and the changed fields.
Unproven: unit test `model_changes_are_audited` (new) on the existing audit ledger.
Status: met

### Removing `DELETE /v1/node/models/{id}`

**MR-R16.** WHEN a caller allowed by MS-R50 deletes an operator-only id, THE SYSTEM SHALL remove it and answer 204; WHEN the id overrides a built-in, THE SYSTEM SHALL remove the operator row and answer 200 with the built-in record now in effect.
Scenario: `an-operator-overrides-a-built-in-model-and-removing-it-restores-the-built-in` (new)
Contract: openapi `DELETE /v1/node/models/{id}` (200, 204)
Status: met

**MR-R17.** WHEN the id is built-in only, THE SYSTEM SHALL answer 409 with a message saying to disable it instead; WHEN no record has the id, 404; neither changes anything.
Scenario: `a-built-in-model-cannot-be-removed-only-disabled` (new)
Contract: openapi `DELETE /v1/node/models/{id}` (404, 409)
Status: met

### Runs

**MR-R18.** WHEN a caller names a model whose record is disabled, THE SYSTEM SHALL refuse the run with the existing allowlist refusal and a message `model '<name>' is disabled on this node`; WHEN an agent's preferred model is disabled, THE SYSTEM SHALL skip it as it skips an off-allowlist preference.
Scenario: `a-disabled-model-is-refused-at-run-start` (new)
Status: met

**MR-R19.** WHEN the node default model's record is disabled and a run names no model and has no usable preference, THE SYSTEM SHALL refuse the run with the message `the node's default model '<name>' is disabled`.
Scenario: `a-disabled-model-is-refused-at-run-start` (new)
Status: met

**MR-R20.** WHEN the resolved model's record does not list `text` in its output modalities, THE SYSTEM SHALL refuse the run with the message `model '<name>' can't be used for chat`.
Scenario: `models-can-be-listed-by-what-they-make` (new; an embedding record is refused as a run model)
Status: met

**MR-R21.** WHEN the resolved model has no record, THE SYSTEM SHALL behave as today (gateway ids priced from the maker's record, other ids unpriced).
Scenario: `gateway-model-id-routes-to-the-gateway` (existing, unchanged)
Status: met

### CLI

**MR-R22.** WHEN an operator runs `vam node models`, THE SYSTEM SHALL print one line per record with id, provider, model name, input and output price in dollars per million tokens, enabled, allowed and source; `add <id>` and `set <id>` (flags for each field; `set` reads the record and sends it whole), `disable <id>` and `enable <id>` (read, flip `enabled`, PUT) and `remove <id>` (DELETE) SHALL call the routes above and print the result or the route's error.
Scenario: `an-operator-manages-models-from-the-cli` (new)
Status: met

## Scenarios

New, written first as `pending`, all `needs: process` with the mock model:

| Scenario | Proves |
|---|---|
| `an-operator-adds-a-model-and-members-see-it-in-the-list` | MR-R7, R8, R12 |
| `an-operator-overrides-a-built-in-model-and-removing-it-restores-the-built-in` | MR-R13, R16 |
| `a-built-in-model-cannot-be-removed-only-disabled` | MR-R17 |
| `a-bad-model-record-is-refused-and-nothing-is-saved` | MR-R11 |
| `a-member-cannot-change-model-records` | MR-R14 |
| `a-disabled-model-is-refused-at-run-start` | MR-R18, R19 |
| `models-can-be-listed-by-what-they-make` | MR-R9, R20 |
| `operator-model-rows-survive-a-restart` | MR-R3 |
| `an-operator-manages-models-from-the-cli` | MR-R22 |
