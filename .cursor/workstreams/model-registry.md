# Workstream: Model records

```yaml
status: active
slug: model-registry
current_phase: release (all phases verified)
branch: feat/model-registry
design_docs:
  - design/model-registry.md            # approved 2026-12-07
specs:
  - spec/features/model-registry/1-model-records.md   # MR1, verified 2026-12-07 (MR-R1 to MR-R22)
  - spec/features/model-registry/2-usage-and-cost.md  # MR2, verified 2026-12-07 (MR-R23 to MR-R31)
  - spec/features/model-registry/3-app-picker.md      # MR3, verified 2026-12-07 (MR-R32 to MR-R36, Squrell-App)
```

## Goal

Models are stored records with an id, provider, prices and modalities; operators add, override,
disable and remove them without a release; usage saves cost and model id per call, with totals by
provider and model; the app picker shows provider and price. Done means MR1 to MR3 are released to
`main` (VAM and Squrell-App) with their scenarios active and green.

## Out of scope

- Custom endpoints or secret names for operator rows (a new egress decision for the owner).
- Calling embedding APIs, seeding an embedding model, image generation (Part 3, feat/multimodal).
- Price history, provider sync, app usage screen, app model edit page.
- Any change to the allowlist, default model or default gateway routes; model ids on the run wire.

## Locked decisions

Do not re-litigate without editing this list.

1. Allowlist and default model stay name-based; `GET/PUT /v1/node/allowed-models` unchanged.
2. Runs name models by name; records carry ids; no guest or broker protocol change.
3. Operator rows get the provider's built-in endpoint and secret name (design §9 answer 1).
4. A record change applies to sessions that start after it; a session keeps its snapshot (answer 2).
5. Usage counts by the run's start day, UTC; calls not bound to a run are left out (answer 3).
6. No embedding model is seeded (answer 4). Routes: `GET /v1/models`, `PUT/DELETE
   /v1/node/models/{id}`, `GET /v1/node/model-usage` (approved by Roshan 2026-12-07).

## Phases

### Phase list (design §8)

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| MR1 | Model records: table, seed, shared list, three routes, CLI | M | nothing | approved 2026-12-07 (coordinator, fast-track) |
| MR2 | Usage and cost: `cost_micro`, `model_id`, `GET /v1/node/model-usage`, `vam node usage` | S | MR1 | approved 2026-12-07; one wave (W0 scenarios + build in one PR, cost) |
| MR3 | App picker shows provider, price, badges (Squrell-App) | S | MR1 | approved 2026-12-07; one wave, Squrell-App PR 72 |

### Phase MR1 — Model records

**Spec:** `spec/features/model-registry/1-model-records.md` (MR-R1 to MR-R22).
**Exit:** the nine scenarios `active` and green; the spec's unit tests green; every MR-R `Status: met`.

#### Code map (VAM `main` 4c354c1)

- Catalog: `crates/vam-inference/src/catalog.rs` (`ModelCatalogEntry:37`, `ModelCatalog::new:139`,
  `add_entry:406`, `get:424`, `gateway_entry:447`, `list_price_entry:481`, `resolve:519`).
  Provider dispatch `vam-inference/src/broker.rs:729-741` (anthropic, openai, openrouter, vercel, mock).
  Cache defaults `vam-inference/src/cache.rs:119` `default_cache_mode`.
- Callers to move to the shared list (non-test vam-orchestrator): `brokers.rs:842` (session broker),
  `run_context.rs:59,393`, `api/run_start.rs:597,616`, `api/outcomes.rs:58`,
  `api/allowed_models.rs:30`; `outcomes.rs:156` and `allowed_models.rs:672` take a catalog param.
  The store (`SqliteWorkflowStore`, `workflow.rs`) reaches every caller, so the shared list lives on it.
- Allowlist and run model: `allowed_models.rs` `resolve_run_model:526` (refusal `:535`),
  `first_allowed_preferred`, `resolve_model_provider:668`, `require_scripted_mode_for_model:438`,
  schema init `:43`. Routes `api/allowed_models.rs`, router `api/mod.rs:175-183`, AppState `api/mod.rs:102`.
- Route pattern: proto messages in `proto/vam/v1/orchestrator.proto`, `json_response` /
  `parse_json_body` (`api/error.rs:369`), shapes in `docs/api/openapi.yaml:277`.
  Scopes `keys.rs` (`BROKERS_ADMIN_SCOPE:14`, `node:read`). Audit: `workflow.rs:3012 record_audit_event`.
- CLI: `crates/vam-cli/src/cmd/node.rs` (`NodeCmd`, `Pa` subcommand pattern `:77`, `pa.rs`).
- e2e: steps `identity-request` (method, path, status, body, fields, contains), `cli`,
  `restart-vamd`, `set-node`, `chat ... refused: true`; pending scenarios need
  `expectFail { step, class: product }`. Mock model is `mock-model` (provider `mock`, scripted node).

#### Scenario delta

All new, `needs: process`, mock model.

| # | Scenario | Proves | Shape |
|---|---|---|---|
| S1 | `an-operator-adds-a-model-and-members-see-it-in-the-list` | R7, R8, R12 | admin PUTs `team-haiku` (anthropic, prices); member GETs `/v1/models`: record present with prices, `source: operator`, no `endpoint`; `allowed` false (allowlist is mock-model only) then true after `set-node` adds it |
| S2 | `an-operator-overrides-a-built-in-model-and-removing-it-restores-the-built-in` | R13, R16 | PUT on `claude-haiku-5-5` with a new price: GET shows it, `source: operator`; DELETE answers 200 with the built-in price; DELETE on an operator-only id answers 204 |
| S3 | `a-built-in-model-cannot-be-removed-only-disabled` | R17 | DELETE `gpt-4o` 409 "disable"; DELETE `no-such-model` 404; GET still shows `gpt-4o` |
| S4 | `a-bad-model-record-is-refused-and-nothing-is-saved` | R11 | PUTs with bad id, provider `acme`, negative price, embedding without dimensions, clashing `modelName`: each 400 naming the reason; GET shows none |
| S5 | `a-member-cannot-change-model-records` | R14 | member PUT and DELETE 403; GET unchanged |
| S6 | `a-disabled-model-is-refused-at-run-start` | R18, R19 | admin disables `mock-model` (PUT, enabled false): chat naming it refused "disabled on this node"; chat naming none refused "default model 'mock-model' is disabled" |
| S7 | `models-can-be-listed-by-what-they-make` | R9, R20 | admin adds an embedding record; `?output=embedding` lists only it; `?output=smell` 400; allowlist includes it; chat naming it refused "can't be used for chat" |
| S8 | `operator-model-rows-survive-a-restart` | R3 | admin adds a record and overrides a built-in; `restart-vamd`; GET shows both operator rows |
| S9 | `an-operator-manages-models-from-the-cli` | R22 | `vam node models add`, list shows it, `disable` shows enabled no, `remove`; error text on a bad provider |

Unit tests the spec names: R1, R2, R4, R5 (incl. the grep check), R6, R10, R15.

#### Waves

| Wave | Items | Turns green | Requirements | Model | Budget | Depends on | Lane | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| W0 | S1 to S9 as `pending` with `expectFail` | none (red for the right reason) | all, as tests | Sonnet 5.5 low | 45 min | spec | no | `CI: scenarios=<S1..S9>` | [x] | #324 |
| W1 | MR1.1 models store: table, seed, effective list, validation (R1-R4, R11); MR1.2 `ModelCatalog` built from records + shared list on the store, callers moved, session snapshot (R5, R6); MR1.3 proto + openapi + `GET /v1/models`, `PUT`/`DELETE /v1/node/models/{id}`, audit (R7-R17); flip S1-S5, S8 `active` | S1, S2, S3, S4, S5, S8 | R1-R17 | Sonnet 5.5 high | 120 min | W0 | no | `CI: scenarios=<S1..S5,S8>` | [x] | #327 |
| W2 | MR1.4 run refusals: disabled, default disabled, text-less (R18-R21); MR1.5 `vam node models` CLI (R22); flip S6, S7, S9 `active` | S6, S7, S9 | R18-R22 | Sonnet 5.5 medium | 75 min | W1 | no | `CI: scenarios=<S6,S7,S9> ` plus the existing allowlist scenarios | [x] | #331 |

Cost: three fast-tier PRs (affected crates + named process scenarios), no microVM lane.

#### Open questions (defaults taken)

1. The models store sits in a new `vam-orchestrator/src/model_records.rs` beside `allowed_models.rs`. Default: yes.
2. `ModelCatalog` gets a constructor from records plus the built-in harness fields; the compiled list stays the seed. Default: yes.
3. A PUT on `mock-model` is allowed only on a scripted node (as the allowlist). Default: yes (S6 needs it).

## Progress log

| Date | Phase | Note |
|---|---|---|
| 2026-12-07 | MR1 | Tracker opened; breakdown W0 + W1 + W2 approved by the coordinator (fast-track) |
| 2026-12-07 | MR1 | W0 merged (#324, 9 pending, 9 red right reason, 0 fix cycles). W1 built: S1-S5, S8 green locally, 0 fix cycles; spec R1 and R11 class A wording (stale built-in rows removed, negative contextWindow refused) |
| 2026-12-07 | MR1 | W1 merged (#327, spec review 17/17 met, CI green). W2 built: S6, S7, S9 green, 0 fix cycles; S7 W0 setup step corrected (allowlist route is name-based); e2e runner removes operator model rows at teardown |
| 2026-12-07 | MR1 | W2 merged (#331; review: preference path now skips text-less records too). MR1 VERIFIED: 9/9 scenarios active and green, 22/22 met, 0 fix cycles |
| 2026-12-07 | MR2 | Built in one wave: 2 scenarios red-right-reason then green; 9/9 met. Catalog keeps record ids (`pricing_record_id`) |
| 2026-12-07 | MR2, MR3 | MR2 merged (#333, CI green) and VERIFIED; MR3 merged (Squrell-App #72, mocks answer GET /v1/models) and VERIFIED. Lane ready for the combined release |
