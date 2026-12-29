---
feature: memory
code: MEB
lane: memory
phase: M9
title: Embeddings from model records and hybrid recall
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_on: 2026-12-08 (VAM #337, 06f4fd4); MEB-R20 unproven until Roshan approves the paid runs
approved_by: coordinator for Roshan (standing rules, 2026-12-07 22:41Z); no paid benchmark runs until Roshan says so
depends_on: [M4, M5, M7 (benchmark baseline), M8 (soft; see Dependencies), model records MR1 and MR2 merged into feat/memory]
design: design/memory-broker.md (Decisions Q2, Q3, Q8, Q9, Q10 and the model records note; §3.1 Embedder adapter and Index rows; §3.5; §3.6; §4 re-embedding and "what goes to an external vector DB"; §6 row M9) and design/memory-personal.md (§4 decision P1, §12 P1); memory-broker.md wins where they differ. Model records: design/model-registry.md §3 "What the memory lane can rely on", §9 answers 1 and 3 (branch feat/model-registry)
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 25, the broker stores, embeds and searches memory with the org's model picked from model records, its key in the vault and its domain on the broker's egress list; vamd runs no memory model and no broker calls a chat model.
  - Agent-runtime 22, brokers/vam-memory stays its own process over HSP; it never reads vamd's database or depends on vam-orchestrator, so it learns the model from install config and gets the key per call.
  - Agent-runtime 6, every scope id comes from the host-stamped CallerContext; vector search is filtered by the same scope key as keyword search.
  - Agent-runtime 24, only what a person said is embedded; nothing about VAM is.
  - Memory tracker 5, no new API route or proto change; the key travels in the existing InvokeRequest.resolved_secrets.
  - Memory-broker design Q9 (OpenAI-compatible /embeddings and sqlite-vec first) and Q10 (broker egress domains from install config), Roshan 2026-12-07.
  - Model records MR §9 answer 1 (operator records use the provider's fixed endpoint and key name, no custom endpoints) and answer 3 (usage counts only calls bound to a run).
---

# M9: Embeddings from model records and hybrid recall

Notes: paths are `feat/memory` at `6067130`; model records code is `origin/feat/model-registry`
(`model_records.rs`, `run_facts.rs::record_model_usage`, `ModelUsage`). "Record" is a model record
(MR1). "Key" is the embedding API key the vault holds. "Live text" is the text of a live fact, or of
a live episode once M8 exists. "Pending" means a live text with no vector for the configured record
id whose text hash matches. Error codes and log rules are those of M4.

## Intent

The org's operator picks an embedding model from model records when installing the memory broker.
The broker then embeds each saved text and each `recall` query with that model through an
OpenAI-compatible `/embeddings` call, stores the vectors with `sqlite-vec` in the tenant's own file,
and answers `recall` by fusing keyword and vector results (reciprocal rank fusion). vamd hands the
broker the key per call, exactly as it does for `vam.web`, and records every embedding call in the
model records usage view. When anything about the embedder is missing or failing, `recall` answers
by keyword alone, as in M4. M9 succeeds when the M7 benchmark shows hybrid beating keyword-only.

## Out of scope

- External vector stores (org Qdrant, Pinecone) as storage (M13); M9 stores vectors only in the
  tenant file.
- Strength or tier in the ranking (M10); near-duplicate check by vector and `replaces` (M11).
- A costed shadow re-embed with an atomic switch on model change, erase of vectors on person or
  Space delete (M12). M9 only never mixes models (MEB-R10).
- Date-window filtering in `recall`, a reranker, an entity list (M15 or later).
- Providers without an OpenAI-compatible embeddings endpoint (Anthropic), Voyage, Cohere, Bedrock,
  local Ollama, custom endpoints or key names: these need model records custom endpoints, an owner
  egress decision (MR §9 answer 1).
- A receipt line for embedding calls; an app screen; any change to the `memory` tool, `remember`
  arguments or the `recall` answer shape.
- New routes, proto messages or fields; any change to the rules file format.

## Requirements

### Install config

**MEB-R1** WHEN `vam node init --broker memory --embedding-model <record id>` runs THE SYSTEM SHALL
read the record from `GET /v1/models?output=embedding` and refuse, writing and registering nothing,
when the record is missing, disabled, does not make `embedding`, has `embeddingDimensions` outside 1
to 4096, or has a provider other than `openai`, `openrouter`, `vercel` (or `mock`, MEB-R17); otherwise
it SHALL add `--embedding-model-id <id> --embedding-model <modelName> --embedding-provider <provider>
--embedding-dims <n>` to `/etc/vam/broker-memory.env` and register the manifest of MEB-R2. Without
the flag it writes and registers exactly what M4 does (keyword only); a re-run with another id
replaces the four flags and re-registers.
Proves: node-init-installs-the-memory-broker-with-an-embedding-model
Status: met

**MEB-R2** WHEN `vam-memory-broker manifest` runs with the four embedding flags THE SYSTEM SHALL print
the M4 manifest plus: egress domain and secret binding `{logicalName: embedding-api-key, vaultKey:
<provider key name>, required: false}` from the provider table (`openai`:
`https://api.openai.com/v1/embeddings`, `openai/api-key`; `openrouter`:
`https://openrouter.ai/api/v1/embeddings`, `openrouter/api-key`; `vercel`:
`https://ai-gateway.vercel.sh/v1/embeddings`, `vercel/api-key`; `mock`: no egress, no binding),
`requiredSecrets: [embedding-api-key]` on `remember`, `recall` (and `ingest` when M8 has added it),
and label `vam.embedding_model: <record id>`; without the flags it prints the M4 manifest unchanged.
Proves: node-init-installs-the-memory-broker-with-an-embedding-model; Unit: vam-memory::manifest::{embedding_flags_add_egress_binding_and_label, no_flags_prints_the_m4_manifest, provider_table_matches_the_catalog_provider_defaults}
Status: met

**MEB-R3** WHEN the broker starts with only some of the four embedding flags, an unknown provider, or
dimensions outside 1 to 4096 THE SYSTEM SHALL exit non-zero before it listens and log which flag is
wrong.
Proves: Unit: vam-memory::serve::bad_embedding_flags_stop_the_broker_before_it_listens
Status: met

### The key, per call

**MEB-R4** WHEN vamd invokes `vam.memory` for an export that lists `embedding-api-key` (the model's
`remember` through `invoke_hosted_tool`; vamd's own `recall`, and `ingest` once M8 exists, through
`invoke_admitted`) THE SYSTEM SHALL resolve that binding with `resolve_secrets_for_caller`, the same
least-privilege rule as every broker call, and put it in `InvokeRequest.resolved_secrets`; a key that
is missing, or that the vault refuses to give this broker (today `resolve_secrets_for_caller` fails the
whole call on `PermissionDenied`, even for an optional binding), leaves the `vam.memory` call to go on
without it, so the answer is keyword-only and never an error. Every other broker keeps today's rule.
Proves: recall-finds-a-fact-by-meaning-with-the-org-embedding-model; Unit: vam-orchestrator::memory_tool::{recall_carries_the_embedding_key_when_bound, a_refused_embedding_key_does_not_fail_the_call}, vam-orchestrator::caller_context::other_brokers_still_fail_on_a_refused_optional_secret
Status: met

**MEB-R5** WHEN the approved `vam.memory` manifest has no `vam.embedding_model` label, or the record it
names is missing, disabled or no longer makes `embedding` THE SYSTEM SHALL send no embedding key on
any `vam.memory` call, so the broker answers by keyword alone (MEB-R14) until the record is fixed or
the operator re-runs MEB-R1.
Proves: recall-falls-back-to-keywords-when-the-embedder-is-down; Unit: vam-orchestrator::memory_tool::a_disabled_embedding_record_withholds_the_key
Status: met

**MEB-R6** WHEN the broker receives a key THE SYSTEM SHALL use it only for embedding requests in that
call, keep it in no file, table, log or later task, and redact it from every error and log line.
Proves: Unit: vam-memory::embed::{the_key_is_never_stored_or_logged, provider_errors_are_redacted}
Status: met

### Embedding

**MEB-R7** WHEN the broker embeds THE SYSTEM SHALL send one `POST` per call to the provider's URL with
`Authorization: Bearer <key>` and `{"model": <modelName>, "input": [texts]}` (mock: in process, no
network), allow at most 2 seconds for it, and accept the answer only when it has one vector per input,
each of exactly the configured dimensions with finite numbers; it L2-normalises accepted vectors. Any
other outcome is a failure of that request: nothing is stored from it.
Proves: Unit: vam-memory::embed::{request_shape_is_openai_compatible, wrong_count_or_dims_is_a_failure, a_slow_provider_times_out_at_two_seconds}
Status: met

**MEB-R8** WHEN a call with a key saves a new live text (a `remember` save, or an M8 episode) THE
SYSTEM SHALL first commit the save exactly as M4 and M8 do, then embed the text in the same call and
store its vector; a failed embedding leaves the text pending and changes neither the answer nor the
saved rows.
Proves: recall-finds-a-fact-by-meaning-with-the-org-embedding-model; Unit: vam-memory::remember::{a_save_stores_its_vector, a_failed_embedding_still_saves_and_leaves_it_pending}
Status: met

**MEB-R9** WHEN any call with a key reaches a scope key THE SYSTEM SHALL add up to 32 pending live texts
of that scope key, oldest first, to the call's one embedding request (together with MEB-R8's text or
MEB-R12's query), so facts saved before M9 or during an outage are backfilled; the broker runs no
background embedding job.
Proves: Unit: vam-memory::embed::{pending_texts_ride_along_up_to_32, backfill_stays_in_the_callers_scope_key}
Status: met

**MEB-R10** WHEN the broker stores or searches vectors THE SYSTEM SHALL keep them in a vector table
(`fact_vectors`, behind the `VectorIndex` trait; `sqlite-vec` is deferred, see Spec changes) in the tenant's own file, each row with the fact id, scope key, record id, dimensions, the
SHA-256 of the embedded text and the time; search reads only rows of the configured record id and
dimensions, and a live text whose only vectors belong to another record counts as pending.
Proves: Unit: vam-memory::store::{vectors_live_in_the_tenant_file, another_models_vectors_are_never_searched}
Status: met

**MEB-R11** WHEN a fact or episode retires (forget, replaced, unused) or is purged (its `fact_texts` row gone,
MEI-R17) THE SYSTEM SHALL delete its vectors in the same transaction (a purged one at rebuild); WHEN `vam-memory-broker rebuild` runs THE SYSTEM SHALL keep vectors whose fact is
live and whose text hash matches, drop the rest, and call no embedder.
Proves: Unit: vam-memory::store::retiring_a_fact_deletes_its_vectors, vam-memory::rebuild::rebuild_keeps_matching_vectors_and_never_embeds
Status: met

### Hybrid recall

**MEB-R12** WHEN `recall` runs with a key and the scope key has vectors of the configured record THE
SYSTEM SHALL embed the query once and take two lists over live facts of the scope key only: the
MB-R22 keyword matches (top 50 by bm25; live facts and, once M8 or M7's importer has written
them, episodes, of any source) and the vector neighbours (top 50 by cosine, kept only at
cosine 0.30 or more); it SHALL rank by reciprocal rank fusion, the sum over the lists a fact is in of
`1 / (60 + rank)`, ties newest first, and answer in the MB-R23 shape, limit and 4 KB. An episode over 300 chars returns MEI-R16's snippet
when it is a keyword match, and its first 300 chars with `…` when only the vector list found it.
Proves: recall-finds-a-fact-by-meaning-with-the-org-embedding-model; Unit: vam-memory::recall::{rrf_fuses_keyword_and_vector_lists, a_weak_vector_match_is_dropped, vectors_of_another_scope_key_are_never_candidates, a_vector_only_long_episode_is_cut_to_300_chars}
Status: met

**MEB-R13** WHEN `recall` builds the vector list THE SYSTEM SHALL apply the scope key filter before the
nearest-neighbour search, so a vector of another person, agent, Space or tenant is never a candidate
and never pushes a fact of this scope out of the top 50.
Proves: Unit: vam-memory::recall::the_scope_filter_runs_before_the_vector_search
Status: met

**MEB-R14** WHEN the broker has no embedding flags, the call has no key, the query embedding fails or
times out, or the scope key has no vector of the configured record THE SYSTEM SHALL answer `recall`
exactly as MB-R22 orders it, never with an error caused by the embedder, and log the fallback reason
as a word (`unconfigured`, `no_key`, `failed`, `timeout`, `no_vectors`) with no query text.
Proves: recall-falls-back-to-keywords-when-the-embedder-is-down; Unit: vam-memory::recall::{each_fallback_answers_like_keyword_search, fallback_logs_carry_no_query_text}
Status: met

**MEB-R15** WHEN the broker sends text to the embedder THE SYSTEM SHALL send only live texts and
`recall` query text (no ids, scope keys, categories or dates), and never write text, query, vector or
key to its log (extends MB-R21).
Proves: Unit: vam-memory::embed::only_text_leaves_the_broker
Status: met

### Usage in the model records view

**MEB-R16** WHEN a call sent one or more embedding requests THE SYSTEM SHALL add a top-level `usage`
array to the call's output, one entry `{"input_tokens": n}` per request sent (n from the provider's
`usage.prompt_tokens`, 0 when absent or when the request failed after sending), on success and on
fallback alike; a call that sent none has no `usage` key.
Proves: Unit: vam-memory::broker::{usage_lists_one_entry_per_request, no_request_no_usage_key}
Status: met

**MEB-R17** WHEN vamd receives a `vam.memory` output with `usage` THE SYSTEM SHALL remove it before
the output is checked (`valid_recall_answer`, or M8's `Ingested f_` check, MEI-R6) or shown to the model, and for each entry call
`record_model_usage` with the call's run id, model id from the approved `vam.embedding_model` label,
that record's `modelName` and provider, the provider's endpoint host, prompt tokens n, completion
tokens 0 and cost `n * price.inputMicro / 1_000_000` rounded down; it records nothing for a call with
no run id (MR §9 answer 3), and records the entry unpriced (model id empty, cost 0) when the record is
gone. The rows then show in `GET /v1/node/model-usage` with no change there.
Proves: recall-finds-a-fact-by-meaning-with-the-org-embedding-model; Unit: vam-orchestrator::memory_tool::{usage_is_stripped_before_the_model_sees_it, each_usage_entry_is_one_priced_call}
An embedding record with input and output price 0 is unpriced too: models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`), MS-R14.
Status: met

### CI, bench and docs

**MEB-R18** WHEN the embedding provider is `mock` THE SYSTEM SHALL embed in process with no network and
no key, deterministically, from a fixed word-to-concept table shipped with the crate (so "car" and
"automobile" share a concept), count input tokens as words; `vam node init` SHALL accept a `mock`
record only on a node in scripted mock mode, as model records do. Unit tests use an `Embedder` trait
fake that can fail, stall and return wrong dimensions; CI needs no network and no real model.
Proves: recall-finds-a-fact-by-meaning-with-the-org-embedding-model; Unit: vam-memory::embed::mock_is_deterministic_and_offline
Status: met

**MEB-R19** WHEN `vam-memory-broker bench-embed --state-dir <dir> --tenant <bench tenant> <four
embedding flags> --key-env <VAR>` runs in a bench build (the same build feature as M7's importer)
THE SYSTEM SHALL embed every pending text of that tenant in batches, refuse a tenant in which any live row has a source other than `import` (M7's importer wrote it, MBM-R2;
no new marker) or while the broker holds the state lock, print the requests and input tokens, and record
no usage (no run); a normal build has no such command.
Proves: Unit: vam-memory::bench::{bench_embed_fills_a_bench_tenant, refuses_a_non_bench_tenant, absent_from_normal_builds}
Status: met

**MEB-R20** WHEN M9 is verified THE SYSTEM SHALL have an M7 result for the same harness, answer model,
judge and data run twice on the M9 build: keyword-only (no embedding flags) and hybrid with the named
record, three runs each, LoCoMo J for categories 1 to 4 and all 5 apart, LongMemEval-S per question
type, tokens per answer; both are written in the tracker's M9 "Benchmark delta". M9's success measure
is that hybrid beats keyword-only overall on both benchmarks beyond the run spread, with no question
type worse by more than the spread plus 2 points.
Proves: Unproven (benchmark report in the tracker; not CI); Unproven: paid runs wait for Roshan's word
Status: pending

**MEB-R22** WHEN M7's `vam-memory-bench` runs system `vam-hybrid` (added by M9; `vam-keyword` is
unchanged) THE SYSTEM SHALL embed the imported turns with the MEB-R19 library function, then call
`vam_memory::recall::recall` in process with the key from `--embedding-key-env` and the same args,
caller and `retrieved.jsonl` shape as MBM-R11, so MEB-R20's two rows differ only in retrieval.
Proves: Unit: vam-memory-bench::vam::{hybrid_uses_the_embedder_fake, hybrid_and_keyword_share_one_retrieved_shape} (fake `Embedder`, no network)
Status: met

**MEB-R21** WHEN M9 ships THE SYSTEM SHALL describe embeddings in
`docs/src/content/docs/hosted/memory.md`: picking an embedding record, the `--embedding-model` flag,
which vault key and egress domain it uses, keyword fallback, where usage shows, that vectors are
personal data kept in the tenant file, and that changing the model re-embeds gradually (MEB-R9,
MEB-R10) until M12.
Proves: Unproven (docs only; the docs build checks the page)
Status: met

## Scenarios to add (pending)

All `needs: process`, scripted mock node, mock chat model and `mock` embedding provider.

- `recall-finds-a-fact-by-meaning-with-the-org-embedding-model`: the operator PUTs record
  `mock-embed` (provider `mock`, output `embedding`, dimensions 64, input price above 0); the piece
  `memory-broker-embedding` registers the MEB-R2 manifest for it. Run 1: the mock calls `remember
  {text: "I drive a red car to work", category: preference, scope: personal}`. Run 2: the mock calls
  `memory {kind: personal, query: "automobile colour"}` and the tool result holds the fact (no query
  word is in the fact, so keyword search alone finds nothing). `GET
  /v1/node/model-usage?by=model` then has a `mock-embed` row with calls at least 2, prompt tokens
  and cost above 0; the model never saw a `usage` key.
- `recall-falls-back-to-keywords-when-the-embedder-is-down`: as above, then the operator disables
  `mock-embed`; `memory {kind: personal, query: "red car"}` still returns the fact, `query:
  "automobile colour"` returns none, and no new `mock-embed` usage is added.
- `node-init-installs-the-memory-broker-with-an-embedding-model`: as
  `node-init-installs-and-registers-the-memory-broker` with `--embedding-model mock-embed`; the env
  file carries the four flags and the registered manifest carries the label; `--embedding-model
  mock-model` (a text record) is refused and nothing is written or registered.

## Build notes (no behaviour change)

- New dependency: `sqlite-vec` (statically linked into the workspace `rusqlite` `bundled` build via
  `sqlite3_auto_extension`), a `vec0` table per tenant file created at the configured dimensions with
  the scope key as a partition key column (MEB-R13). `reqwest` as `vam-web` uses it.
- The manifest stops being one `const`: `manifest::manifest_json(Option<&EmbeddingConfig>)`; the
  e2e piece equality test (`equals_the_e2e_piece_manifest`) covers `memory-broker` (no config) and
  the new `memory-broker-embedding` piece (mock config).
- The provider table lives in the broker (lock 22: no `vam-orchestrator` dependency);
  `provider_table_matches_the_catalog_provider_defaults` checks hosts and key names against
  `vam-inference`'s catalog as a dev-dependency only.
- vamd side, all in `memory_tool.rs` and the `vam.memory` branch of `host_tools.rs`: resolve the
  binding on the `invoke_admitted` path (MEB-R4), check the label's record against the shared list
  (MEB-R5), strip and record `usage` (MEB-R17) before `valid_recall_answer`, which accepts exactly
  two keys. `ModelUsage` comes from `origin/feat/model-registry`.
- Retiring deletes vectors inside the existing retire transaction (`store.rs`), so the one-mutex
  rule of M4 holds.
- If M8 merged first, its `ingest` export gets `requiredSecrets: [embedding-api-key]` and its
  episode save calls the MEB-R8 path; if M9 merges first, M8 does both.

## Dependencies and size

Size **M**: one new embedder module, a vector table, fusion in `recall`, a manifest builder, a CLI
flag, and a small vamd change (key on the admitted path, label check, usage strip and record).

- Hard: M4 and M5 (built), and model records MR1 and MR2 merged into `feat/memory` (records listed
  by `?output=embedding`, `record_model_usage`, scripted-mode `mock` provider).
- M7: needed for the success number, not for the code. M9 can be built in parallel with M7 and M8,
  but must not merge until M7's keyword-only baseline is recorded on the same harness (MEB-R20).
- M8: soft. Episodes are most of what gets embedded and the biggest benchmark gain comes from
  searching them by meaning, so the "after" number means most with M8 in. Recommended order: M7, M8,
  M9, with M9 building alongside M8.

## Later, tracked

External Qdrant and Pinecone storage (M13); strength in ranking (M10); vector near-duplicates
(M11); costed shadow re-embed, vector erase on person or Space delete (M12); date-window filter,
reranker, entity list (M15); receipt count of embedding calls; Voyage, Cohere, Bedrock, Ollama and
custom endpoints (needs model records custom endpoints); a separate key just for embeddings; tuning
the 0.30 cut-off and RRF k from M7 results.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | MEB-R10, build note "sqlite-vec" | A/B | coordinator informed (Roshan's Q9 named sqlite-vec first) | W1 | sqlite-vec deferred behind `VectorIndex`; brute force first cut: vectors are little-endian f32 BLOBs in `fact_vectors` (migration 4), cosine in Rust over the scope key's rows only. The crate is not in the lock or the registry offline and adds a release-target and licence risk; a later `VectorIndex` impl swaps it in. Cost O(rows x dims) per recall. |
| 2026-12-08 | MEB-R2, MEB-R18 | A | W1 default (tracker open question 2) | W1 | `mock` gets the same binding shape with vault key `mock/api-key` and no egress, so a key is present for the mock embedder (it ignores the value). |
| 2026-12-08 | MEB-R2 | A | W1 default (tracker open question 3) | W1 | The manifest's egress domain is the provider URL's host (`api.openai.com`, `openrouter.ai`, `ai-gateway.vercel.sh`); the full URL stays in the broker's provider table. |
| 2026-12-08 | MEB-R1 | A | W3 default (tracker) | W3 | `vam node init --embedding-model` reads the record before anything is written, so it needs a running node and an API key that can read models; a run without the flag writes the keyword-only file (it drops earlier embedding flags, so every init that keeps embeddings repeats the flag). |
| 2026-12-08 | MEB-R4, MEB-R5 (scenario `recall-falls-back-to-keywords-when-the-embedder-is-down`) | A | W3 | W3 | M8 keeps each chat message as an episode, so the scenario's later chat messages no longer name "automobile". Its `then` still reads `"calls":2,` while the node prints int64 as strings (`"calls":"2"`); the scenario stays `pending` (R5, R14) until its owner corrects that line. |
| 2026-12-08 | MEB-R5, MEB-R14, MEB-R17 (proof) | A | orchestrator 2026-12-08 | M9 PR | E1 and E2 (new in this phase, never active) compared usage `calls` as JSON numbers, but the node prints int64 as strings (`"calls":"2"`); the checks now match the string form and name the model row, so E1's `lacks` is no longer vacuous. Same behaviour. E2's chat words reworded ("ride") because M8 stores chat messages as episodes. The harness gained an optional `bindingId` on secret pieces so `mock-embedding-key` needs no pinned destination. |
| 2026-12-08 | MEB-R1 | A | review of M9 PR | M9 PR | `vam upgrade` keeps the installed embedding model: it passes a hidden `vam node init --keep-embedding` when `broker-memory.env` has the four flags, and `node init` then reuses them without calling the node (an explicit `--embedding-model` wins). `node init` without either flag stays keyword-only, as written. |
| 2026-12-08 | MEB-R5, MEB-R14, MEB-R17 (proof) | A | review of M9 PR | M9 PR | With M8's ingest now embedding and recording usage, E2 counts four calls (the save and its ingest, the first recall and its ingest) where it counted two. Its mid-run check only asks that a `mock-embed` usage row exists (the first recall's ingest lands after the run ends, so a count there would race); the final check is four, not five, after the record is disabled. Same behaviour. |
| 2026-12-27 | MEB-R8, MEB-R15 | B | Roshan (ME1 spec) | ME1 | A new fact is embedded before it is saved, for the check for similar facts (ME-R101, `spec/features/memory/10-repairs.md`). |
| 2026-12-29 | MEB-R4, MEB-R7, MEB-R9, MEB-R15 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | `suggest` gets the key and embeds the person's message alone, in one request of at most 1 second, with the one-call lock let go (ME-R407). |
| 2026-12-29 | MEB-R8 | B | Roshan 2026-12-29 (ME5 spec) | ME5 | A fact changed through a route is not embedded then; a later call of a run embeds it (ME-R513, `spec/features/memory/13-memory-routes.md`). |

## Open questions (each with a recommended answer)

1. **How the broker learns the org's model.** Options: (a) install config, `vam node init
   --embedding-model <record id>` writing flags into the broker's env file; (b) vamd stamps the
   model on every call (needs a new protocol field); (c) the rules file (would need rules format
   v2, and egress still has to come from install config). Recommended: (a). It follows Q10, adds no
   route or field, and the broker never reads vamd's database (lock 22). Cost: a model change means
   re-running `node init`.
2. **[Roshan] New host-read manifest label `vam.embedding_model`.** vamd reads it to withhold the
   key when the record is disabled (MEB-R5) and to price usage from the record vamd trusts, not an
   id the broker reports (MEB-R17). No proto change: labels already exist, and `vam.host_only` is
   the precedent. Recommended: yes.
3. **[Roshan] New host-read `usage` key in the broker's tool output (MEB-R16, MEB-R17).** It is the
   only way usage reaches `run_models` without a proto change: the broker cannot write vamd's
   database. vamd strips it, so the model never sees it. The alternative, an
   `InvokeResponse.usage` proto field, breaks memory tracker lock 5. Recommended: the output key,
   read only from `vam.memory`.
4. **[Roshan] The broker gets the provider key vamd already uses for chat** (`openai/api-key` and
   so on), because model records fix the key name by provider (MR §9 answer 1). It is resolved per
   call, least privilege, never stored (MEB-R4, MEB-R6). Recommended: yes for M9. A separate
   embedding-only key comes later with custom key names in model records.
5. **Embed in the call or after it.** The key exists only during a call (HSP pattern), and usage
   must come back in the response. Recommended: in the call, at most 2 seconds, one batched request
   (MEB-R7 to MEB-R9). It adds roughly 100 to 300 ms to `remember` and `recall` while the provider
   is up and at most 2 s when it hangs.
6. **Who pays for backfill.** Recommended: the run that makes the call, capped at 32 texts, and only
   texts of its own scope key (MEB-R9), so one person's run never pays for another person's memory.
   Calls with no run id are not recorded, per MR §9 answer 3.
7. **Model change before M12.** Recommended: never mix models; old vectors are ignored and texts
   re-embed gradually through backfill, with recall falling back to keywords for texts that are not
   yet re-embedded (MEB-R10). M12 adds the costed shadow switch.
8. **Receipt line for embedding calls** (design §7 Q11). Recommended: defer. Cost shows in the
   usage view now; a receipt field is additive later.
9. **Success threshold (MEB-R20).** Recommended: hybrid beats keyword-only overall beyond the
   spread, with no question type worse by more than spread plus 2 points. Beating mem0 OSS
   (design §5) stays the lane target, not M9's gate.
10. **Cut-off and fusion constants.** Recommended: in code (cosine 0.30, RRF k 60, top 50 per list),
    not in the rules file (version 1 refuses unknown keys); tune from M7.

The paid hybrid run embeds about 250k texts for LongMemEval-S (MEB-R19, MEB-R20) and needs the owner's word. Items 2, 3 and 4 add a host-read protocol convention or widen who holds a provider key, so they go
to Roshan. No requirement adds a route, a proto message or field, or changes a locked decision.
