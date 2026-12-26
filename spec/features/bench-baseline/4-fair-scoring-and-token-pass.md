---
feature: bench-baseline
code: BB (BB1 to BB3 used ids up to BB-R54; BB4 uses BB-R60 to BB-R77)
lane: feat/bench-baseline
phase: BB4
title: Fair scoring and Token Pass runs
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (thread "Run and review the VAM baseline benchmark", 2026-12-24 04:38Z: "OK", questions 1 to 4 as recommended)
approved_at: 2026-12-24
spec_page: https://claude.ai/artifact/KHBqLpM1h9EkAF6daJBY7q
design: design/bench-baseline-part-1.md (sections 5, 6, 8, 9) plus the owner-approved plan below; BB4 is not on the design's phase list, added by the approval of this spec
plan: https://claude.ai/artifact/28sDZChbHJt7wXod9jGFkD (Roshan, 2026-12-23 19:05Z, "OK" to the four models, bench fixes first, model entries and key choice on the lane, about 0.20 USD for Lite)
findings: https://claude.ai/artifact/3EvEXn8aeBgbpTuTiWoXKk (Check 1)
tracker: this file
depends_on: BB3 (spec/features/bench-baseline/3-run-inputs-and-card.md, verified)
new_routes: []
changed_routes: []
new_protocol: []
new_build_options: []
new_dependencies: []
new_secrets:
  - VERCEL_TOKEN_PASS_KEY (repository secret, added by Roshan 2026-12-23; read by bench.yml only)
locked_decisions_relied_on:
  - bench.yml is dispatch-only; a key is in the environment of one step and the key grep covers all output.
  - Committed cards and findings notes are never edited (BB-R49), so Check 1 keeps its old scores.
  - Existing stop route ends a parked run and a follow-up may continue the thread (scenarios stop-denies-a-pending-approval, follow-up-continues-after-stop).
  - The gateway is transport only. The model list holds the price (catalog.rs, gateway_entry), except for BB-R67's four models, priced by bench/prices.json (BB-R72). No longer: the code holds no price, models-screen MS2 (`spec/features/models-screen/2-prices-only-from-records.md`).
  - Paid runs need Roshan's word; pass runs are covered by the approved plan.
---

# BB4: Fair scoring and Token Pass runs

## Intent

Make a BFCL slice score mean what BFCL means by it, and let `bench.yml` run four open-weights models
on Roshan's Vercel Token Pass. The workflow never swaps one key for the other; that the pass key cannot
spend paid credits rests on its own Vercel setting ("Restrict to Token Pass only"). After BB4 the owner thread
can run the probes and the plan's four windows with no more code.

## Out of scope

- Any model run other than free mock runs (the probes and the rounds come after BB4).
- VAM's own behaviour: prompts, tools, routes, profiles, and the "VM tools instead of connector tools"
  finding (goes to the tool-understanding work).
- The "model alone" control, resuming a stopped run from `bench.yml`, and merging two runs of one model into one card
  (a second DeepSeek run gets its own card).
- Rescoring or editing Check 1's cards.
- The other items in the bench follow-ups list.
- Taking the existing prices out of `catalog.rs`, and the 0.50 USD default run limit (the models screen
  work, thread "Add a models screen with prices").
- Integers reaching MCP servers as decimals (a VAM fix of its own).

## Requirements

### Scoring

**BB-R60** WHEN the bridge grades a single-turn case that BFCL checks with its AST checker THE SYSTEM
SHALL set `pass` and `bfclError` from the `firstStep` calls it is sent (BB-R61). A relevance case SHALL
pass when its first step has a call BFCL can decode, an irrelevance case when it has none. The case's
`calls` and tool-choice facts SHALL be the first step's too. The multi-turn rule SHALL stay as it is.
Proves: (Python tests: `test_bfcl_bridge.py` `test_repeat_after_first_step_passes`,
`test_wrong_first_step_fails_after_a_right_retry`, `test_parallel_calls_in_one_step_pass`,
`test_split_parallel_calls_fail`, `test_relevance_and_irrelevance_use_the_first_step`,
`test_multi_turn_rule_unchanged`)
Status: met

**BB-R61** WHEN a single-turn case ends THE SYSTEM SHALL read the thread's messages (`view=all`, all
pages), take the first assistant message with a bench tool call, and send that message's bench calls
(name and arguments as the model wrote them, in order) as `firstStep` in `/control/grade`; the bridge
SHALL give them the same name and integer handling as recorded calls. A call VAM refused before it
reached the bridge SHALL count, since BFCL would grade it too; arguments that are not a JSON object
SHALL fail an AST case as `ast_decoder:decoder_failed`. Unreadable messages, or recorded calls with no
first step found, SHALL make the case a `bench` fault, never a pass or a fail.
Proves: (Rust unit tests: `bench_slice.rs` `first_step_from_messages`, `builtin_steps_are_skipped`,
`refused_call_is_in_the_first_step`, `missing_first_step_is_a_bench_fault`; Python test:
`test_first_step_bad_arguments_fail`; end to end: the BB-R70 mock run)
Status: met

**BB-R62** WHEN a single-turn bench tool is called THE SYSTEM SHALL answer
`{"ok": true, "note": "Call recorded. This test tool returns no data, and calling it again returns the same answer."}`.
Multi-turn answers SHALL stay as they are.
Proves: (Python test: `test_single_turn_reply_text`)
Status: met

**BB-R63** WHEN a case line is written THE SYSTEM SHALL give every entry of `calls` its `turn`, and add
`firstStepCalls` (the number of calls graded as the first step; null for multi-turn cases). There SHALL
be one score: no all-calls score in lines or rows.
Proves: (Rust unit test: `bench_slice.rs` `case_line_has_turn_and_first_step`)
Status: met

**BB-R73** WHEN the thread of a single-turn case shows its first step and the run has recorded that
reply's usage THE SYSTEM SHALL stop the run through the existing stop route, and grade the case with
`ended: firstStep`. The bridge SHALL hold the answer to a single-turn bench call until 1.5 seconds after the
runner sends the stop, at most 20 seconds in all, so the model is not asked again. A run that ends or parks by itself first SHALL be graded as
before; a stop that fails on a run still going SHALL make the case a `bench` fault.
Proves: (Python test: `test_single_turn_answer_is_held`; Rust unit test: `bench_slice.rs`
`first_step_done_needs_the_reply_usage`; end to end: the BB-R70 mock run)
Status: met

### Faults and resuming

**BB-R74** WHEN a run of a case failed with HTTP 401 or 403 from the provider or gateway, or no run of
the case got a model reply (no `inference.completed` event), however it ended, THE SYSTEM SHALL class
the case `infra`. The bridge's own faults SHALL still come first.
Proves: (Rust unit test: `bench_slice.rs` `failure_class_order`)
Status: met

**BB-R75** WHEN a slice run is given `--resume <bench-cases.jsonl>` THE SYSTEM SHALL keep that file's
`agent` cases, run every other case of the slice, and write one full set of lines and rows; the reported
spend SHALL include the kept cases, the cap SHALL cover only the new ones, and the results SHALL say how
many were kept (`resumedCases`).
Proves: (Rust unit test: `bench_slice.rs` `resume_keeps_finished_cases_only`; end to end: a local mock
run resumed from part of its case lines)
Status: met

**BB-R76** WHEN the resume file can't be read, is from another slice version or model, was scored by an
older rule, names an unknown case or one case twice, or is the new run's own output, THE SYSTEM SHALL
exit 2 before a node starts.
Proves: (Rust unit test: `bench_slice.rs` `resume_keeps_finished_cases_only`)
Status: met

### The test agent

**BB-R77** WHEN a slice case runs THE SYSTEM SHALL tell the bench agent, in its own instructions, that
the user's files, folders, "current directory" and "workspace" are in the bench service when that
service has file tools. VAM's own instructions SHALL stay as they are.
Proves: (the piece `e2e/world/agent-for-the-bfcl-bench.yaml`, checked by `vam-e2e check`; the BB-R70
mock run shows the line in the agent's system prompt. Unproven: that it changes what a model does,
which needs a paid run)
Status: met

### Parked runs

**BB-R64** WHEN a run parks on a question to the user (approval kind `question`) before the case's last
turn THE SYSTEM SHALL stop that run through the existing stop route, load the next turn, and send its
text in the same thread; the case SHALL be graded as usual. The case line SHALL count every question,
one on the last turn included, in `questionsAsked`; a question on the last turn SHALL end the case as
`ended: parked`, as today.
Proves: (Rust unit tests: `bench_slice.rs` `question_park_goes_on`, `last_turn_question_is_counted`;
end to end: the BB-R70 mock run)
Status: met

**BB-R65** WHEN a run parks on anything else before the case's last turn THE SYSTEM SHALL end the case
as `failureClass: agent`, `ended: parked`, not as a bench fault, and grade the turns it reached.
Proves: (Rust unit test: `bench_slice.rs` `approval_park_is_the_agents`)
Status: met

### Spend

**BB-R66** WHEN a case takes a slice run past its cap THE SYSTEM SHALL include that case in the reported
`spendMicro`, so it equals the sum of the case lines' `usd`, and stop as today.
Proves: (Rust unit test: `bench_slice.rs` `stopping_case_is_in_the_spend`)
Status: met

### Token Pass

**BB-R67** WHEN VAM's built-in model list is read THE SYSTEM SHALL hold these entries, reachable by
their gateway ids, with tool support and with every price field 0 (not set):

| Gateway id | Context | `thinking` | `thinking_off` |
|---|---|---|---|
| `deepseek/deepseek-v4.1-flash-1214` | 1,048,576 | `keep` | as `deepseek-v4-pro` |
| `zai/glm-5.3-flash` | 1,000,000 | `strip` | empty |
| `zai/glm-5.3` | 1,000,000 | `strip` | empty |
| `moonshotai/kimi-k3.1-pro` | 1,000,000 | `keep` | empty |

All four take `reasoning_field: reasoning_content`, `tool_choice: false`, an empty `effort_field` and
profile `open-strong`, as the open-weights entries already in the list do. Existing entries and the
default model SHALL not change, and a preference that names only provider `deepseek` or `zai` SHALL
still resolve to today's entry.
Proves: (Rust unit tests: `catalog.rs` `token_pass_models_carry_behaviour_and_no_price`,
`provider_only_preference_is_unchanged`; the existing catalog tests)
Status: met

**BB-R72** WHEN a slice run uses a model listed in `bench/prices.json` THE SYSTEM SHALL work out each
case's cost from the receipt's tokens at that file's prices (uncached input, cached input, output;
cached tokens the provider did not report count as full-price input) and use it for `usd`, the spend and
the cap. The file SHALL hold, per gateway id, the three prices in USD per million tokens, the source
link and the date read, and only the bench runner reads it:

| Gateway id | Input | Cached input | Output |
|---|---|---|---|
| `deepseek/deepseek-v4.1-flash-1214` | 0.15 | 0.003 | 0.60 |
| `zai/glm-5.3-flash` | 0.15 | 0.03 | 0.50 |
| `zai/glm-5.3` | 1.40 | 0.26 | 4.40 |
| `moonshotai/kimi-k3.1-pro` | 2.00 | 0.20 | 10.00 |

These are the list prices Vercel meters the pass by (docs/ai-gateway/token-pass, read 2026-12-23), so
the cap follows the allowance. WHEN a real model has a price in neither the file nor the model list THE
SYSTEM SHALL refuse the run before the first case. Models not in the file SHALL keep today's cost, from
the receipt.
Proves: (Rust unit tests: `bench.rs` `file_price_costs_a_case`, `unknown_cache_is_full_price`,
`no_price_anywhere_is_refused`, `other_models_keep_the_receipt_cost`)
Status: met

**BB-R68** WHEN `bench.yml` is dispatched with the new input `key` THE SYSTEM SHALL use the repository
secret `VERCEL_AI_GATEWAY_API_KEY` for `credits` (the default) and `VERCEL_TOKEN_PASS_KEY` for
`token-pass`. A step SHALL output only the secret's name, and the bench step SHALL read that one secret
by name. WHEN the chosen secret is missing the job SHALL fail with one `::error::` line before a node
starts, and SHALL never use the other key instead.
Proves: (script test: `scripts/ci/test-bench-inputs.sh` checks `scripts/ci/bench-key.sh` (value to
secret name, unknown value refused) and that `bench.yml` names neither secret outside that script; CI:
`actionlint`; the missing-secret stop is checked by the reviewer, since no test can unset the secret)
Status: met

**BB-R69** WHEN the plan job reads the inputs THE SYSTEM SHALL check the whole model list and refuse,
before any bench job starts, `key: token-pass` with a model outside BB-R67's four, and `key: credits`
with one of the four. `mock: true` SHALL need no key and skip both checks.
Proves: (script test: `scripts/ci/test-bench-inputs.sh`, one case per rule and a mixed model list)
Status: met

### Record and boundaries

**BB-R70** WHEN a free mock slice run plays THE SYSTEM SHALL have its `simple_python` case repeat its
call after the first answer, and its `multi_turn_miss_param` case make the first turn's expected calls
and then ask through `ask_user` instead of replying; all 15 cases SHALL pass, with
`ended: firstStep` on the first (stopped before its repeat) and `questionsAsked: 1` on the second.
Proves: (Python test: `test_mock_scripts_repeat_and_ask`; CI: one mock dispatch with `slices=bfcl` on
the lane)
Status: pending (the same 15 mock cases pass on a local process-mode node, 2026-12-25; the bench.yml dispatch waits for GitHub Actions)

**BB-R71** WHEN a slice job prints `BENCH-META` THE SYSTEM SHALL add `key`; WHEN `bench-card` writes a
card THE SYSTEM SHALL say `Single-turn cases are scored on the first step, as BFCL does`, and label spend `list price, covered by Token Pass`
for a `token-pass` job. A log without `key` SHALL show `-`, and one without first-step scores SHALL be named as such.
Proves: (Rust unit tests: `bench_card.rs` `first_step_is_said`, `token_pass_spend_label`,
`old_log_shows_dash`; the golden file, updated)
Status: met

## Notes for the build

- Files: `e2e/public/bfcl_bridge.py` and its tests, `crates/vam-e2e/src/bench_slice.rs`, `crates/vam-e2e/src/bench.rs`,
  `crates/vam-e2e/src/bench_card.rs`, `crates/vam-e2e/src/steer.rs` (its stop helper), `crates/vam-inference/src/catalog.rs`,
  `.github/workflows/bench.yml`, `scripts/ci/check-bench-inputs.sh`, `scripts/ci/bench-meta.sh`,
  `scripts/ci/bench-key.sh` (new), `scripts/ci/bench-key-scan.sh` (new), `bench/prices.json` (new), `scripts/ci/test-bench-inputs.sh`, `bench/baselines/README.md`,
  `e2e/README.md`.
- The GitHub `a && b || c` form falls through to `c` when `b` is an empty secret. For BB-R68 that would
  send pass runs to the paid key.
- Prices stay out of `catalog.rs` because Roshan wants every model price to come from records
  (2026-12-24 04:34Z). The bench can't use a record for these models yet: vamd prices a gateway id by the
  maker's built-in entry, and `PUT /v1/node/models/{id}` refuses providers `zai`, `deepseek` and
  `moonshotai`. The models screen work changes the first; the price file can then hold the Claude prices.
- `tokensIn` includes cached tokens. vamd sees no price for the four models, so its own 0.50 USD run
  limit never stops them; the runner's cap does. In Check 1 no Beast case shows a stop by that limit.
- First steps come from the transcript, not from run events: the broker sends a reply on before it
  records `inference.completed`, so a tool call can be logged ahead of its own step.
- Vercel's model list (2026-12-23) offers GLM 5.3, GLM 5.3 Flash and Kimi K3.1 Pro no way to switch
  thinking off, hence the empty `thinking_off`. The `thinking` values are copied from the closest
  existing entries (Kimi's is a guess) and the probe checks them; a correction is a declared spec change.
- `ModelCatalog::resolve` picks the first map entry for a provider-only preference, so two entries of
  one provider make it random; BB-R67 needs a fixed pick.
- Stop is used for a parked question, not an answer: an answer resumes the same run, which would not
  see tools added for the next turn. The model may see "stopped by user" before the next turn.
- The plan job needs a checkout to run the input check.
- Size M. Commit straight to the lane, no wave PR, as in BB3: local tests, clippy and script tests,
  then one mock dispatch. Full CI runs once, on the lane's next release PR.

## After BB4 (owner thread)

1. Probes on the pass: 15 cases each on DeepSeek, GLM 5.3 Flash and GLM 5.3; 3 on Kimi. They confirm
   the key, tool calls, caching and real usage.
2. The plan's four windows, sized by the probes. Caps at list price: DeepSeek 5, GLM Flash 4, GLM 16,
   Kimi 4 USD.
3. Lite on the 30 shared cases with `key: credits`, cap 0.40 USD (expected about 0.20).
4. Cards and one findings note.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-23 | BB-R25, BB-R34, BB-R35 (BB2) | B | Roshan, 2026-12-24, with this spec | - | Single-turn pass now comes from the first step; `/control/grade` takes `firstStep`; case lines and rows get new fields. |
| 2026-12-23 | BB-R24, BB-R28, BB-R37 (BB2) | B | Roshan, 2026-12-24, with this spec | - | The single-turn reply text, and two mock scripts, change. |
| 2026-12-23 | BB-R31, BB-R32 (BB2) | B | Roshan, 2026-12-24, with this spec | - | A question before the last turn no longer ends the case; other parks count as the agent's, as R32 already says. |
| 2026-12-23 | BB-R33 (BB2) | B | Roshan, 2026-12-24, with this spec | - | Reported spend includes the stopping case. Not in the approved plan; found in Check 1. |
| 2026-12-23 | BB-R38 (BB2), BB-R40, BB-R41, BB-R46 (BB3) | B | Roshan, 2026-12-24, with this spec | - | `key` input and its checks; `key` in the meta line; both pass rates and the spend label on the card. Refusing `credits` for the four models is not in the approved plan. |
| 2026-12-24 | BB-R61 | A | build | - | A case that already ended on a provider or node fault stays `infra` when its thread can't be read; it is never a pass or a fail either way. |
| 2026-12-24 | BB-R72 | A | build | - | Tokens are the case line's own, from the runs' `inference.completed` events (what a receipt sums up), since a parked run has no receipt. A called model that reports no tokens has an unknown cost, which stops a capped run. |
| 2026-12-24 | BB-R67 | A | build | - | A provider-only preference picks the provider's first model by name, for every provider (it was the map's random order). Other benches refuse an entry with no price, as they refused an unlisted model. |
| 2026-12-24 | BB-R70, BB-R71 | A | build | - | bench.yml fails a mock slice run without the repeat or the question. A card from a log without the new fields says its pass rate counts all calls. |
| 2026-12-24 | BB-R68 | A | build | - | The bench step also searches all its output for the exact key it used, on every way it can end, so the key grep covers a key of any shape. Without a clean scan the output is dropped and the job fails. Script test: a made-up key with neither known prefix. |
| 2026-12-25 | BB-R32 (BB2), BB-R74 | B | Roshan, 2026-12-25 ("you asked for approving 3 fixes, I would say yes") | - | A refused key, and a case that never got a model reply, are technical faults, not the model's misses. |
| 2026-12-25 | BB-R60, BB-R61, BB-R63, BB-R70, BB-R71, BB-R73 | B | Roshan, 2026-12-25, same message | - | A one-turn case ends after the model's first step. The all-calls score goes away. Relevance and irrelevance also read the first step, since a refused call never reaches the bridge. |
| 2026-12-25 | BB-R75, BB-R76 | B | Roshan, 2026-12-25, same message | - | A stopped run can continue. Was out of scope; from `bench.yml` it still is. |
| 2026-12-25 | BB-R73 | A | build | - | A stop kills the guest first, then waits up to 10 seconds for a call left open, so the bridge lets the held answer go 1.5 seconds after the stop is sent. Seen on a local process-mode node only, not yet in a microVM. |
| 2026-12-26 | BB-R77 | B | Roshan, 2026-12-26 03:17Z ("go ahead and fix the agent instructions on telling where the user files are") | - | BFCL's file cases say "my current directory", which also fits VAM's own workspace. Several-turn scores from before this line can't be compared with later ones. |
