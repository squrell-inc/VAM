---
feature: memory
code: MBM
lane: memory
phase: M7
title: Memory benchmark harness (keyword baseline)
status: shipped
shipped_on: 2026-12-08 (release PR to main)
verified_on: 2026-12-07 (VAM #335, 39c10fd); MBM-R20 unproven until Roshan approves the paid runs
approved_by: coordinator for Roshan (standing rules, 2026-12-07 22:41Z); no paid benchmark runs until Roshan says so
depends_on: [M4, M5]
design: design/memory-broker.md (section 5 incl. "Replay path", section 6 row M7, section 7 Q10, Decisions Q2) and design/benchmark.md (sections 3, 4); memory-broker.md wins where they differ
tracker: .cursor/workstreams/memory.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Agent-runtime 22, brokers/vam-memory stays its own process and never depends on vam-orchestrator; the bench crate depends on the vam-memory library, never on vamd.
  - Agent-runtime 24, memory holds only what a person said; bench data lives only in a bench tenant on a test node.
  - Agent-runtime 25, no model call and no embedding inside the broker; the answer and judge models are called by the bench tool only.
  - Memory tracker 5, no new API route or proto change.
---

# M7: Memory benchmark harness (keyword baseline)

Notes: paths are `claude/memory-specs-789` after M6. "Bench build" means `vam-memory` built with
cargo feature `bench`; release builds select packages with `-p` (`scripts/release/build.sh:92`),
so the feature is never on in a shipped binary. Dataset names: LoCoMo (`locomo10.json`) and
LongMemEval-S (`longmemeval_s`).

## Intent

Get one honest number for today's broker before M8 and M9 change it. An offline, operator-only
`vam-memory-broker import` (bench builds only) loads a benchmark's conversation turns, with their
own dates, into an empty bench tenant. A separate bench tool, `vam-memory-bench`, outside vamd and
the shipped broker, downloads LoCoMo and LongMemEval-S at bench time, turns them into one import
format, runs today's keyword `recall` for each question, asks an answer model, scores with an LLM
judge, and writes a results file to `bench/results/memory/`. A small Python runner gives mem0 OSS
the same turns and questions, and the same answer and judge step scores it. Later phases rerun the
tool and add their row, so each one shows before and after.

## Out of scope

- Live ingest (M8), embeddings and hybrid search (M9), strength and decay (M10).
- Any vamd, runtime, proto, route, manifest or receipt change.
- Asking questions through vamd threads with the `memory` tool (Later, tracked 1).
- Running any benchmark in CI; any network call or real model in CI.
- Publishing on the docs site, a CI regression gate on these numbers.

## Requirements

### Import (broker, bench builds only)

**MBM-R1** WHEN `vam-memory` is built without cargo feature `bench` (the default, every release
build) THE SYSTEM SHALL have no `import` subcommand, so `vam-memory-broker import` exits non-zero
as an unknown subcommand, and the manifest is unchanged.
Proves: Unit (`cargo test -p vam-memory`, no features): vam-memory::cli::import_is_absent_without_the_bench_feature; `scripts/release/test/build.test.sh` asserts the release build line names no `bench` feature and no `vam-memory-bench` package
Status: met

**MBM-R2** WHEN `vam-memory-broker import --state-dir <dir> --tenant <id> --file <turns.jsonl>
[--rules <file>]` runs in a bench build THE SYSTEM SHALL, for each line `{user, agent, text,
said_at}` (RFC 3339), append in one transaction an `added` event and a personal fact with
valid-from = `said_at`, recorded = now, category and lobe `episode`, source `import` (the same
storage shape as M8's episodes, MEI-R11, which differ only in source `said` and no `import` marker), its
`fact_texts` row (MB-R28) and its FTS row; events hold id and SHA-256 only. It prints counts,
never text.
Proves: Unit: vam-memory::import::{turns_become_facts_with_their_own_dates, the_event_holds_no_text, output_has_counts_only}
Status: met

**MBM-R3** WHEN the tenant database already holds any event, or the state lock is held by a
running broker THE SYSTEM SHALL refuse with exit non-zero and write nothing.
Proves: Unit: vam-memory::import::{a_tenant_with_memory_is_refused, a_running_broker_blocks_import}
Status: met

**MBM-R4** WHEN any line is bad (not JSON, a missing field, a bad time, empty text, text over 500
chars, a user or agent the scope key cannot hold), the tenant id is invalid (`valid_tenant`), or a
scope would pass the cap (the rules file's `max_facts.personal` before M8; once M8 is built the 20000
episode cap of MEI-R13, since imported rows are lobe `episode` and then count as episodes) THE SYSTEM SHALL check the whole file before
writing, refuse naming the first bad line number, and write nothing.
Proves: Unit: vam-memory::import::{a_bad_line_is_named_and_nothing_is_written, text_over_500_chars_is_refused, a_scope_over_the_cap_is_refused}; after M8 the same test runs against the episode cap (M8 owns that change)
Status: met

**MBM-R5** WHEN `rebuild` runs on an imported tenant THE SYSTEM SHALL produce the same facts,
with the same valid-from times, and today's `recall` finds them; facts recorded at import time are
not retired as unused by MB-R16 within the retention days.
Proves: Unit: vam-memory::import::{rebuild_keeps_imported_dates, imported_facts_are_not_retired_on_recall}
Status: met

### Bench tool (`bench/memory`, package `vam-memory-bench`)

**MBM-R6** WHEN the workspace is built THE SYSTEM SHALL keep `vam-memory-bench` (`publish = false`)
out of every shipped crate's dependencies and out of the release binary list; it depends on
`vam-memory` with feature `bench` and on no vamd crate (`vam-orchestrator`, `vam-runtime`).
Proves: Unit: vam-memory-bench::layout::{no_workspace_crate_depends_on_the_bench, the_bench_uses_no_vamd_crate}; `scripts/release/test/build.test.sh` (as MBM-R1)
Status: met

**MBM-R7** WHEN `vam-memory-bench fetch` runs THE SYSTEM SHALL download each dataset from the URL
pinned in `bench/memory/datasets.toml` into the cache dir (`$VAM_BENCH_DATA`, default
`target/bench-data`), check its SHA-256 against the pinned one, and on mismatch delete the file and
exit non-zero. No dataset file is committed; every other command reads only the cache.
Proves: Unit: vam-memory-bench::fetch::{a_matching_hash_is_kept, a_hash_mismatch_is_refused_and_nothing_is_kept} (local `file://` fixtures, no network)
Status: met

**MBM-R8** WHEN the LoCoMo adapter runs THE SYSTEM SHALL write one scope per conversation (user
`locomo-<sample_id>`, agent `urn:vam:bench:memory`), one turn line per dialogue turn with text
`<speaker>: <text>` (plus ` [shared image: <blip_caption>]` when present), `said_at` = the
session's date plus one second per turn index, and one question line `{id, category, question,
answer, question_date}` per QA item, `question_date` being the last session's date.
Proves: Unit: vam-memory-bench::locomo::{turns_carry_speaker_and_session_date, questions_keep_their_category, fixture_parses}
Status: met

**MBM-R9** WHEN the LongMemEval-S adapter runs THE SYSTEM SHALL write one scope per question (user
`lme-<question_id>`), every haystack turn with text `user: <text>` or `assistant: <text>` and
`said_at` from `haystack_dates` plus one second per turn index, and one question line with
`question_type`, `question_date`, `answer` and `abstention: true` for ids ending `_abs`.
Proves: Unit: vam-memory-bench::longmemeval::{each_question_has_its_own_scope, turns_carry_role_and_date, abstention_is_marked}
Status: met

**MBM-R10** WHEN an adapter meets a turn over 500 chars THE SYSTEM SHALL split it at word
boundaries into lines of at most 500 chars with the same speaker prefix and `said_at`; both
systems get the same `turns.jsonl` and `questions.jsonl`, and `turns.jsonl` is MBM-R2's format.
Proves: Unit: vam-memory-bench::normal::{a_long_turn_splits_on_words, the_turn_file_is_the_import_format}
Status: met

**MBM-R11** WHEN the bench retrieves for system `vam-keyword` THE SYSTEM SHALL run the import
(MBM-R2, same library function) into a fresh state dir with a bench rules file
(`max_facts.personal: 10000`), then call `vam_memory::recall::recall` in process per question with a
caller stamped for that scope (tenant `bench`, empty `run_source`, empty `app_id`) and args
`{scope: personal, query: <question, cut at a word boundary to 500 chars>, limit: 10}`, and write
`retrieved.jsonl` `{question_id, system, items: [{date, text}], context_bytes, latency_ms}`.
Proves: Unit: vam-memory-bench::vam::{retrieval_uses_todays_recall, the_query_is_the_question_text, retrieved_lines_have_the_shared_shape}
Status: met

**MBM-R12** WHEN the mem0 runner (`bench/memory/mem0/run.py`, `mem0ai` pinned to one exact version
in `requirements.txt`) runs THE SYSTEM SHALL add each scope's turns with `user_id` = the scope user
and text `[<said_at date>] <text>`, with mem0's LLM set to the run's answer model and its embedder
named in its config file, then `search(question, user_id, limit=10)` per question, and write
`retrieved.jsonl` in MBM-R11's shape with `system: mem0-oss@<version>`.
Proves: Unit: vam-memory-bench::retrieved::a_mem0_fixture_file_parses (the runner itself needs network and is not run in CI)
Status: met

**MBM-R13** WHEN the answer step runs THE SYSTEM SHALL build each prompt from the one template
`bench/memory/prompts/answer.txt` (question, question date, items as `- (<date>) <text>`),
identical for every system, call an OpenAI-compatible `/chat/completions` at `--base-url` with
`--answer-model`, temperature 0 and a fixed output-token cap, and record prompt and completion
tokens per answer. The key comes from an env var only and is never written to a file or log.
Proves: Unit: vam-memory-bench::answer::{every_system_gets_the_same_prompt, usage_is_recorded, the_key_is_never_written}
Status: met

**MBM-R14** WHEN the judge step runs THE SYSTEM SHALL score each answer with `--judge-model` using
the dataset's standard judge prompt (`prompts/judge-locomo.txt`, the mem0 paper's J prompt;
`prompts/judge-longmemeval-<type>.txt`, the LongMemEval per-type prompts), parse the verdict
strictly (an unparsable verdict is wrong and counted `judge_unparsed`), and compute token F1
locally.
Proves: Unit: vam-memory-bench::judge::{verdicts_parse_strictly, unparsable_counts_wrong, f1_matches_reference_cases}
Status: met

**MBM-R15** WHEN `vam-memory-bench run` is about to call any model THE SYSTEM SHALL print the
planned call count (questions x systems x runs x 2) and stop unless `--yes` is given, and refuse to
start without an explicit `--base-url` (no default endpoint).
Proves: Unit: vam-memory-bench::run::{no_model_call_without_yes, no_default_endpoint}
Status: met

**MBM-R16** WHEN a run is stopped and started again THE SYSTEM SHALL reuse answers and verdicts
cached in the cache dir by (question, system, run index, model, prompt SHA-256) and call the model
only for the missing ones.
Proves: Unit: vam-memory-bench::run::a_resumed_run_calls_only_for_missing_items
Status: met

**MBM-R17** WHEN scoring THE SYSTEM SHALL repeat answer and judge `--runs` times (default 3) over
one retrieval per system, and report per dataset and system: J mean and spread over runs; LoCoMo
overall for categories 1 to 4 and category 5 separately, and per category; LongMemEval-S overall,
per `question_type` and for abstention; F1; mean context bytes and answer tokens per question;
`vam-keyword` recall latency p50 and p95; counts of questions, errors and `judge_unparsed`.
Proves: Unit: vam-memory-bench::score::{locomo_category_5_is_separate, longmemeval_reports_each_type, spread_is_over_runs}
Status: met

**MBM-R18** WHEN a run finishes THE SYSTEM SHALL write `bench/results/memory/<YYYY-MM-DD>-<dataset>.json`
holding, per system row: system id and version (VAM git commit, mem0ai version), dataset name and
SHA-256, answer model, judge model, prompt SHA-256s, runs and the MBM-R17 numbers; and regenerate
the table `bench/results/memory/README.md` from every result file. Committed files hold no dataset
text, question, gold or model answer; per-question outputs stay in the cache dir.
Proves: Unit: vam-memory-bench::report::{the_result_file_names_models_and_hashes, the_result_file_holds_no_dataset_text, the_table_is_regenerated_from_all_files}
Status: met

**MBM-R19** WHEN CI runs THE SYSTEM SHALL test the whole pipeline (adapt, import, recall, answer,
judge, score, report) on tiny fixtures (`bench/memory/tests/fixtures/locomo-mini.json`,
`longmemeval-mini.json`, a few hand-written turns each) with a scripted mock model behind the same
`ChatModel` trait, with no network and no key.
Proves: Unit: vam-memory-bench::pipeline::the_mini_datasets_score_end_to_end_with_a_mock_model
Status: met

**MBM-R20** WHEN M7 closes THE SYSTEM SHALL have one committed result file per dataset with rows
`vam-keyword` and `mem0-oss`, same answer and judge model, 3 runs, as the lane's baseline (the
tracker's "Benchmark delta" for M8 onward names it). Paid runs need the owner's word
(`design/benchmark.md` §4).
Proves: Unproven (the result files themselves; reviewed at phase close)
Status: pending
Unproven: paid runs wait for Roshan's word

## Scenarios to add

None. M7 changes no vamd or runtime behaviour; the unit tests above and MBM-R19's mini-dataset
pipeline test are its proof. Must stay green: the M4 to M6 memory scenarios (shipped broker unchanged).

## Build notes (no behaviour change)

- Broker: new `import.rs` behind `#[cfg(feature = "bench")]` and a `Store::import_turns` entry
  that takes valid-from explicitly (today `save_fact_keyed` sets valid-from = recorded); the
  subcommand and the bench tool call the same function. Rebuild copies `source` (built in W1: the
  `added` event's `detail` now holds `source`, `said` for a save and `import` here; replay reads it and
  treats an event without it, every M4 to M6 one, as `said`), so `import` survives.
- `bench/memory` joins workspace `members` (CI tests it); release builds never select it. Uses the
  workspace `reqwest`, so `Cargo.lock` gains no new crate if possible.
- Scale: LongMemEval-S is about 500 scopes x ~500 turns in one tenant; cap 10000 per scope holds.

## Later, tracked

1. End-to-end mode: each question in a fresh vamd thread, the answer model calling the `memory`
   tool (design §5's wording); needs vamd and the M5 path, so much heavier.
2. Full-context baseline (design §5; ~57M input tokens per LongMemEval-S run).
3. A second, open-weight answer model row (design Q10).
4. VAM tasks: teach once (U7), poisoning, App isolation, save precision (design §5).
5. Decay on and off comparison (M10); docs-site page; a CI gate on regressions.
6. M6 open question 4: measure the `on_request` brief budget and propose a shorter one.
7. mem0 ingest repeated per run (ingest variance), not only answer and judge.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | `design/benchmark.md` decision 7 | B | pending owner (OQ1) | spec | A second harness for memory QA datasets, outside the scenario runner; results under `bench/results/memory/`, not the task-set JSON. |
| 2026-12-07 | design `memory-broker.md` §5 "fresh thread" | A | pending owner (OQ2) | spec | M7 retrieves through the library `recall` directly, not through a vamd thread and the `memory` tool; end-to-end is Later 1. |
| 2026-12-07 | MBM-R5 (build note "Rebuild copies `source`") | A | coordinator for Roshan (plan OQ1 default) | W1 | The note was not true of M4 to M6: neither the `added` event nor replay carried `source` (replay wrote `said`). W1 stores `source` in the event `detail` and replay reads it, defaulting to `said`; no migration, no proto change. |

## Open questions (each with a recommended answer)

1. **Second harness.** `design/benchmark.md` decision 7 (proposed) says "no second harness".
   Recommended: allow this one as a scoped exception. LoCoMo and LongMemEval are thousands of
   retrieval QA items scored by a judge, not k-trial scenarios with a `then`.
2. **Retrieval direct, not through vamd.** Recommended: yes for M7. It is how mem0's own eval
   runs (search, then answer), needs no vamd, and the only variable between rows is retrieval.
3. **Which turns are imported.** Recommended: both LoCoMo speakers and both LongMemEval roles,
   prefixed, the same for both systems. M8's person-only ingest gets its own row later.
4. **Models.** Recommended: answer Claude Sonnet 5.5 (design Q10), judge the same model at
   temperature 0 with the standard prompts, named in every row; mem0's LLM = the answer model,
   embedder its default (an OpenAI key at bench time).
5. **Spend.** mem0 on LongMemEval-S needs one or more model calls per added turn (~250k turns).
   Recommended: run LoCoMo first, show the cost, then ask the owner before LongMemEval-S.
6. **New stored values.** Lobe and category `episode` and source `import` appear before M8.
   Recommended: yes; no proto or route change, and M8 reuses `episode`. M8 and M9 treat every row of
   lobe `episode`, whatever its source, the same: never retired as unused, outside the fact caps,
   embedded by M9, restored by `rebuild` (MEI-R13, MEI-R17, MEB-R11). M9's `bench-embed` finds a
   bench tenant by every live row having source `import` (MEB-R19).
7. **Python in the repo.** Recommended: yes for the mem0 runner only, pinned, run by an
   operator in a venv, not in CI.

No requirement adds a route, proto field or locked-decision change; OQ1 touches a proposed
benchmark decision.
