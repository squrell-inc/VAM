# Model records and usage

Status: **approved 2026-12-07** (design approved on the owner's go-ahead, all four
recommended answers taken). Read against VAM `main` at `4c354c1` and Squrell-App `main` at
`7b3b53c`. Lane branch: `feat/model-registry` (VAM and Squrell-App). Specs:
`spec/features/model-registry/<n>-<slug>.md`.

Part 2 of the model records scope (approved 2026-12-07). Part 1 is the file update fix
(`design/file-update.md`, lane `fix/file-update`); Part 3, image generation, builds on this
part's table later.

## 1. What it solves

The model list is compiled into `vam-inference/src/catalog.rs`, so adding a model or fixing a
price needs a release. `run_models` counts tokens but saves no cost and no model id, so no
one can see what each provider costs. The cost of each call is already worked out (the
broker's completion callback in `vam-orchestrator/src/brokers.rs` gets `spend_micro`); it is
just not saved per model. About eight places build their own copy of the list with
`ModelCatalog::new()` (run start, allowed models, outcomes, run context, the session broker).

## 2. How it works

Changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R10 to MS-R18: the built-in list holds no price, and a record's own price comes before the maker's.

```mermaid
flowchart TD
  S[vamd starts] --> T[Write built-in list into models table as source builtin, leave operator rows alone]
  T --> L[Build one shared list from the table: operator row wins over built-in with the same id]
  O[Operator: vam node models add, set, disable, remove] --> P[PUT or DELETE /v1/node/models/id]
  P --> V{Valid?}
  V -- no --> E[400 with the reason, nothing saved]
  V -- yes --> W[Save row] --> L
  L --> G[GET /v1/models: app picker shows provider, price, badges]
  L --> R[Run starts: allowlist by name as today]
  R --> C{Record found, enabled and can make text?}
  C -- no --> X[Refused with a clear error]
  C -- yes --> B[Session broker gets a snapshot of the list]
  B --> I[Each call: cost worked out from the record]
  I --> U[(run_models: tokens plus cost_micro and model_id)]
  U --> Q[GET /v1/node/model-usage and vam node usage]
```

A running session keeps the snapshot it started with. A price change or a disabled model
applies to sessions that start after it.

```mermaid
stateDiagram-v2
  [*] --> Builtin: vamd start seeds it
  Builtin --> Overridden: operator PUT on the same id
  Overridden --> Builtin: operator DELETE, built-in row comes back
  [*] --> OperatorOnly: operator PUT on a new id
  OperatorOnly --> [*]: operator DELETE
  Builtin --> Builtin: new release refreshes its values
```

`enabled` is a field on any of these, set by PUT. A built-in row can't be deleted, only
disabled.

## 3. Data

Changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R10 to MS-R18: records also hold a long cache write price, and the seed never writes prices.

New table `models`, written by vamd at start (source `builtin`) and by the operator routes
(source `operator`):

| Column | Type | Meaning |
|---|---|---|
| `id` | TEXT, primary key with `source` | Slug `[a-z0-9][a-z0-9._-]{0,63}`. Built-in rows use the model name with each `/` as `--`. |
| `source` | TEXT | `builtin` or `operator`. An operator row wins over a built-in row with the same id. |
| `provider`, `model_name`, `display_name` | TEXT | `model_name` is what runs and the allowlist use; unique across effective records. |
| `endpoint`, `secret_ref` | TEXT | From the built-in list; for operator rows fixed by provider (no custom endpoints in this cut). |
| `price_input_micro`, `price_output_micro`, `price_cache_read_micro`, `price_cache_write_micro` | INTEGER | Micro-USD per million tokens, never negative. 0 cache price means "use the input price", as today. |
| `context_window`, `embedding_dimensions` | INTEGER | Dimensions only for records that make `embedding`, otherwise 0. |
| `supports_tools`, `supports_structured_output`, `enabled` | INTEGER 0/1 | |
| `input_modalities`, `output_modalities` | TEXT (JSON list) | Reads: `text image audio video`. Makes: `text image audio video embedding`. |
| `updated_at`, `updated_by` | INTEGER, TEXT | Operator user id, or `vamd` for the seed. |

Harness-only fields stay in code: thinking adapter, profile, cache mode, retention and the
long-cache write price. A built-in row keeps them from the built-in entry with the same id;
an operator row gets the provider defaults (`default_cache_mode`). Gateway ids (for example
`anthropic/claude-haiku-5.5` via `vercel`) are still priced from the maker's record.

Two new columns on `run_models`, written by the broker callback: `cost_micro INTEGER NOT NULL
DEFAULT 0` (summed per call) and `model_id TEXT NOT NULL DEFAULT ''` (the record that priced
the call). Rows from before the upgrade read as unpriced.

### What the memory lane can rely on

- A record can make `embedding`, with `embedding_dimensions` and an input price.
  `GET /v1/models?output=embedding` lists them, so the org's embedding model is picked from
  model records by id.
- Any host-side writer can add usage with the same store call (run id, model id, provider,
  tokens, cost); embedding calls record input tokens only. They then show in
  `GET /v1/node/model-usage` with no change here.
- Not here: calling an embedding API or choosing the default embedding model (memory lane,
  agent-runtime locked decision 25). A record that can't make `text` is refused as a run's
  model.

## 4. Interfaces

Changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R10 to MS-R18: `prices.cacheWriteLongMicro` is a new field.

Shapes in `docs/api/openapi.yaml`, messages in `proto/vam/v1/orchestrator.proto`, like every
route. No guest or broker protocol change.

| Route | Scope | Request → response | Errors |
|---|---|---|---|
| `GET /v1/models` | `node:read` | Optional `?output=<modality>` → `{models:[{id, provider, modelName, displayName, inputModalities, outputModalities, contextWindow, embeddingDimensions, supportsTools, supportsStructuredOutput, prices:{inputMicro, outputMicro, cacheReadMicro, cacheWriteMicro}, enabled, allowed, source}]}`. No endpoint or secret name. | 400 unknown modality; 401; 403 |
| `PUT /v1/node/models/{id}` | `users:admin` or `brokers:admin` | `Idempotency-Key`. Whole record (fields above minus `source`, `allowed`) → 200 record. New id adds; a built-in id is overridden. | 400 bad id, unknown provider or modality, negative or too-large price, embedding without dimensions, `modelName` used by another id; 403 |
| `DELETE /v1/node/models/{id}` | `users:admin` or `brokers:admin` | `Idempotency-Key` → 200 with the record now in effect (the built-in one again), or 204 when the id is gone | 404 unknown id; 409 built-in only ("disable it instead"); 403 |
| `GET /v1/node/model-usage` | `brokers:admin` | `?from=&to=` (UTC days, default last 30, at most 366) `&by=provider\|model` → `{from, to, by, rows:[{provider, modelId, model, calls, promptTokens, completionTokens, costMicro}], totals, unpricedCalls}` | 400 bad date, range or `by`; 403 |

CLI: `vam node models` (list), `vam node models add|set <id> ...`, `vam node models
disable|enable <id>`, `vam node models remove <id>`; `vam node usage [--by provider|model]
[--from] [--to]`. `set` reads the record and sends it whole.

App: the model picker reads `GET /v1/models` and shows provider, input and output price and
badges (tools, image input) for allowed models. No edit page in this cut.

Unchanged: `GET/PUT /v1/node/allowed-models`, the default model, the default gateway, runs
naming models by name.

## 5. Permissions and safety

- Reading records: `node:read`, as allowed models today. Changing records: `users:admin` or
  `brokers:admin` (MS-R50). Reading node-wide usage: `brokers:admin`, since usage covers every user's spend.
- Provider must be one the broker can call: `anthropic`, `openai`, `openrouter`, `vercel`.
  Endpoint and secret name come from the provider, not the request, so an operator can't send
  a user's API key to a new host. No new egress.
- Limits: 500 records per node, text fields 256 characters, prices up to $10,000 per million
  tokens.
- Every PUT and DELETE writes an audit event (existing audit ledger) with the operator, id
  and changed fields.
- A disabled or text-less model is refused at run start with `failed_precondition`, naming
  the model. The receipt keeps the model name as today.

## 6. Failure paths

Changed by models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R10 to MS-R18: a record with input and output price 0 is unpriced, and a gateway name uses its own record first.

- vamd crashes mid-seed: the seed is one transaction and runs again on start.
- An operator row becomes invalid after an upgrade: it is skipped with a warning in the log
  and node status; the built-in row with that id, if any, is used.
- The allowlist names a model with no record: as today (gateway id priced from the maker,
  unknown id costs 0 and counts in `unpricedCalls`).
- Default model disabled: runs that name no model get `failed_precondition` "the node's
  default model is disabled".
- Record changed during a run: that run keeps its snapshot; the next session uses the new one.
- Usage write fails: logged as today; the call still succeeds.

## 7. What it changes in existing designs

| Piece | Effect |
|---|---|
| Model catalog (`catalog.rs`) | Builds on: becomes seed data and keeps harness fields |
| `ModelCatalog::new()` callers | Extends: read one shared list held by vamd |
| `run_models` and the broker callback | Extends: cost and model id saved |
| Allowlist, default model, gateway rules | Builds on: unchanged; disabled check at run start (in the approved scope) |
| Squrell-App `ModelSelector.tsx`, `services/models.ts` | Extends: shows record details |
| Agent-runtime locked decision 25 (embedding model in broker config) | Builds on: records can hold it |

No deviation from a locked or approved decision. All four routes were approved by the owner
on 2026-12-07.

## 8. Phases

1. **MR1 Model records** (M): models table and seed, one shared list, `GET /v1/models`, PUT
   and DELETE, `vam node models`. Depends on nothing.
2. **MR2 Usage and cost** (S): `cost_micro` and `model_id` on usage,
   `GET /v1/node/model-usage`, `vam node usage`. Depends on MR1.
3. **MR3 App picker** (S, Squrell-App): picker shows provider, price and badges from records.
   Depends on MR1; can run beside MR2.

## 9. Answered questions (2026-12-07)

1. Operator-added models use the provider's fixed endpoint and key name; custom endpoints
   (self-hosted, Azure) later, as a new egress decision for the owner.
2. A change to a record applies only to sessions that start after it.
3. Usage counts by the run's start day (UTC) and leaves out calls not bound to a run.
4. The first cut seeds no embedding model.
