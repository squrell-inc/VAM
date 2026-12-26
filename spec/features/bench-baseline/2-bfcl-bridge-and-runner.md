---
feature: bench-baseline
code: BB (BB1 used BB-R1 to BB-R16; BB2 uses BB-R20 to BB-R39; BB3 starts at BB-R40)
lane: feat/bench-baseline
phase: BB2
title: BFCL bridge and runner
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (thread "Spec the BFCL bridge and runner (BB2)", 2026-12-19 03:45Z: "Ok", questions 1 to 5 as recommended)
approved_at: 2026-12-19
verified_at: 2026-12-19 (VAM PR 498: Python tests 26 pass, self-check 200/200; mock slice bench.yml run 50443062024 15/15 pass; mock tasks run 50441714725 green; spec review all of BB-R20..R39 met)
design: design/bench-baseline-part-1.md (sections 2, 3 issues 2, 4, 5, 6, 4 "The slice", 5 "Data", 6 "Bench bridge", 7, 8, 13 row BB2)
scope: https://claude.ai/artifact/L8wUxiWnahfjrBRXA5ajd1 (Part 1)
design_page: https://claude.ai/artifact/WGG6AN7QJqNVmS3j2dJBDQ
tracker: this file
depends_on: BB1 (spec/features/bench-baseline/1-bench-seam.md, verified; VAM PR 497, f818188)
new_routes: []
changed_routes: []
new_protocol: []
new_build_options: []
new_dependencies:
  - "bfcl-eval 2026.3.23 (Apache 2.0), wheel installed with --no-deps and --require-hashes, in the bench job and the checks job only; no other Python package (approved by Roshan by name in the design, 2026-12-18 18:16Z, question 3)"
locked_decisions_relied_on:
  - The bench runs real models on the microVM node with the test-only `bench-bridge` vamd (BB1, BB-R3 to BB-R10); `https://bench-bridge.invalid/mcp` is the only mapped URL.
  - The process lane stays mock-only; BB2 does not use it.
  - The connection refresh route takes `approveDrift: true` to accept a changed tool list (used as is, as by `bench-agent-picks-the-right-tool-of-forty`).
  - The runner's spend cap stops starting new trials past `--max-usd` (exit code 3, rows kept).
  - A real model sees neither the `e2e-step:` marker nor the `mock-script:` id (engine chat text rule).
  - Requirement ids never appear in scenario files or tests' names.
  - VAM commits carry no AI attribution (AGENTS.md), only Roshan's Signed-off-by.
---

# BB2: BFCL bridge and runner

## Intent

Run a fixed slice of about 200 BFCL cases through VAM's real agent loop on the bench node and score
each with BFCL's own checker. BB2 adds the pinned slice file, a small Python bench bridge (one
case's tools over MCP, call recording, BFCL grading), the runner's slice driver (cases, multi-turn
follow-ups, tool refresh between turns, failure classes, per-case lines and rows), and the bench
job wiring a free mock run needs, so that a `bench.yml` dispatch with `mock=true slices=bfcl` is
green in CI.

## Out of scope

- The `cases` input of `bench.yml`, the dated card files (`bench/baselines/...`), the findings
  note template, and Check 1 (probe, Lite, Beast paid runs): BB3 and the owner thread.
- τ² (Part 2), the VAM-only slice (Part 3), BFCL memory, web search, Java, JavaScript and format
  sensitivity categories.
- Any VAM route, proto field, table, event, prompt, tool or harness profile change.
- Merging slice results into `bench/results/` (`bench-merge`): slice results are never published there.
- Any change to scenario runs without `--slice` (today's `--bench`, `--grid`, task sets).
- Any paid run. BB2 is proved by tests and a free mock run only.

## Requirements

### The slice

**BB-R20** WHEN `python3 -I e2e/public/make_bfcl_slice.py` runs against the installed `bfcl-eval`
THE SYSTEM SHALL write `e2e/public/bfcl-slice.yaml` byte for byte the same on every run (seed
`20261218`), holding `bfclVersion: 2026.3.23`, `seed`, `sliceVersion: bfcl-2026.3.23-s1`, and one
ordered `cases` list of 200 `{id, category}` entries with the per-category counts of design §4
(Lite column); the first 100 entries SHALL be exactly the Beast column's counts, and within each
block of 100 the categories SHALL interleave round-robin in design §4's table order, so the first N
cases of any small N span several categories; each category's Beast cases SHALL be the first ones of
that category's Lite cases, so both models share the same 100.
Proves: (Python test: `e2e/public/test_bfcl_bridge.py` `test_slice_is_reproducible` regenerates into
a temp file and compares bytes; `test_slice_counts` checks both columns, the interleave and that every
Beast case of a category is among that category's first entries)
Status: met

**BB-R21** WHEN the slice script picks cases THE SYSTEM SHALL draw only from cases whose every
non-empty turn is exactly one `user` message (no `system` message), whose function names are at most
56 characters after dots become underscores, and (for the multi-turn categories) whose involved
classes are not `WebSearchAPI` or a memory class; it SHALL write the count of excluded cases per
category and reason as a comment block at the top of the file.
Proves: (Python test: `test_slice_eligibility`, every listed case is checked against the three rules)
Status: met

### The bench bridge (`e2e/public/bfcl_bridge.py`, runner only)

**BB-R22** WHEN the bench bridge starts THE SYSTEM SHALL import BFCL's checker from `bfcl-eval`
2026.3.23 installed with `--no-deps` from `e2e/public/requirements-bfcl.txt` (one line, the wheel's
sha256, installed with `--require-hashes`), and no other third-party package; it SHALL put a stub of
`bfcl_eval.constants.model_config` in place before the import, holding one entry `vam-bench` with
`underscore_to_dot: true`, and SHALL make no outbound network connection while serving and grading.
Proves: (Python test: `test_imports_with_no_other_packages` in a venv holding only that wheel;
`test_no_network`, which makes `socket.create_connection` and `socket.getaddrinfo` raise and runs one
single-turn and one multi-turn case end to end)
Status: met

**BB-R23** WHEN the bridge receives `POST /control/case {id, turn: 0}` for a slice case THE SYSTEM
SHALL load that case fresh (state reset, call record cleared) and answer `{tools, turns,
toolsChanged: true}`, where `tools` is the case's functions (multi-turn: the involved classes' docs
minus `excluded_function`) with dots in names replaced by underscores and parameter types cast with
BFCL's `GORILLA_TO_OPENAPI` mapping exactly as BFCL's `_cast_to_openai_type` does (ported, since its
module needs packages we don't install); an unknown id SHALL answer 404.
WHEN it receives `{id, turn: n}` with n > 0 for the loaded case THE SYSTEM SHALL keep the case's
state, start recording turn n, add the case's `missed_function` entries for turn n if any, and answer
`toolsChanged: true` only when the list changed.
Proves: (Python tests: `test_case_tools_single_turn` (dotted name, `dict` and `float` casts),
`test_case_turns_keep_state`, `test_miss_func_adds_the_tool_at_its_turn`, `test_unknown_case_404`)
Status: met

**BB-R24** WHEN vamd sends MCP `initialize`, `tools/list` or `tools/call` to the bridge's `POST /mcp`
THE SYSTEM SHALL answer with the loaded case's tools; record every `tools/call` (name, arguments,
turn) in order; answer a single-turn case's call with the JSON text `{"ok": true}`; and execute a
multi-turn case's call on that case's live BFCL class instances (initial state from
`initial_config`), answering BFCL's own result text, or BFCL's own error text for a bad call. With
no case loaded it SHALL answer an MCP error and record nothing.
Proves: (Python tests: `test_mcp_lists_the_loaded_tools`, `test_single_turn_call_answers_ok`,
`test_multi_turn_call_runs_bfcl_class` (a `cd` then `ls` shows the moved directory),
`test_no_case_mcp_error`; end to end: the BB-R37 mock run)
Status: met

**BB-R25** WHEN the bridge receives `POST /control/grade {reply}` THE SYSTEM SHALL grade the recorded
calls the way BFCL's `eval_runner` grades that category: `irrelevance` and `live_irrelevance` pass
with no recorded call; `live_relevance` passes with at least one; the other single-turn categories go
through `ast_checker` (language Python, model name `vam-bench`, recorded calls as `[{name: args}]`);
multi-turn cases fail as `multi_turn:force_terminated` when the turn count differs, else go through
`multi_turn_checker`, with live execution kept apart from grading's own fresh instances. It SHALL
answer `{pass, bfclError, calls, expected, firstCallRight, wrongTool, noCall, extraCalls,
irrelevantCall}` (fields as in design §5; `bfclError` is BFCL's `error_type`, null on a pass); 409
with no case loaded; and 500 with the exception text when the checker throws.
Proves: (Python tests: `test_grade_irrelevance`, `test_grade_wrong_function_name` expects
`simple_function_checker:wrong_func_name`, `test_grade_multi_turn_force_terminated`,
`test_grade_409_without_case`, `test_grade_500_on_checker_error`)
Status: met

**BB-R26** WHEN the bridge's own ground truth is replayed as the model's calls for every case of the
slice THE SYSTEM SHALL grade all 200 as a pass, and the bridge SHALL refuse to start if any fails or
the check takes over 60 seconds (`--self-check`, run once by the runner at bridge start, whatever
`--cases` says).
Proves: (Python test: `test_every_slice_ground_truth_passes`; the runner's start log line
`bfcl bridge: self-check 200/200`)
Status: met

**BB-R27** WHEN the bridge starts THE SYSTEM SHALL listen only on `127.0.0.1` at the port given;
require `Authorization: Bearer <token>` (token from the `BFCL_BRIDGE_TOKEN` environment variable,
never logged) on every `/control/*` request, answering 401 without it; serve `/mcp` without auth (the
bench connection has none, BB-R10); and answer `GET /control/health` with `{ok: true, bfclVersion:
"2026.3.23", sliceVersion}`.
Proves: (Python tests: `test_binds_loopback_only`, `test_control_needs_the_bearer`, `test_health`)
Status: met

**BB-R28** WHEN `bfcl_bridge.py mock-scripts --out DIR` runs THE SYSTEM SHALL write one mock script
per slice case it can script, named `bfcl-<case id>.json`, with rules keyed by step label `t<n>` per
turn. A single-turn case gets all its ground-truth calls in one reply (`toolCall` plus
`alsoToolCalls`), then a short text reply. A multi-turn turn gets its calls in order, each next call
after the previous tool's result, then a short text reply; a multi-turn case that repeats a function
name within a turn gets no script. Every slice category SHALL have at least one script. An irrelevance case
gets a text reply with no call; arguments come from the ground truth's first accepted value per
parameter (positional arguments named from the function doc); scripts SHALL load through the runner's
mock loader.
Proves: (Python tests: `test_mock_scripts_shape`, `test_every_category_has_a_script`; Rust unit test: `bench_slice.rs`
`bfcl_mock_scripts_load` loads a fixture script through `MockScripts::load_dir`)
Status: met

### The runner's slice driver (`vam-e2e run --bench --slice bfcl`)

**BB-R29** WHEN `vam-e2e run --bench --slice bfcl` is given THE SYSTEM SHALL need `--firecracker` and
either `--mock` or `--real --model`, accept `--cases all|N` (default `all`; N = the first N slice
entries) and `--max-usd`, and exit 2 before any build or node start with a one-line reason when given
`--scenarios`, `--grid`, `-k`, `--task-set-version`, `--recorded`, an unknown slice name or a bad
`--cases`; without `--slice` every existing flag works as today. Slice runs exit 0 when done, 3 at
the spend cap, 4 when stopped on faults (BB-R33), 2 on refused input and 1 on any other error.
Proves: (Rust unit tests: `run_cmd.rs` `slice_flags_are_checked` one case per refused form;
`no_slice_keeps_today` with today's flag sets)
Status: met

**BB-R30** WHEN a slice run starts THE SYSTEM SHALL start the bridge with the Python in
`VAM_E2E_BFCL_PYTHON` (default `python3`) on a free loopback port with a fresh bearer, wait for its
health and self-check, set `VAMD_BENCH_MCP_URL=http://127.0.0.1:<port>/mcp` for vamd, then create
the connection with id `bench` (`https://bench-bridge.invalid/mcp`, no auth) and the bench agent from the new
world piece `agent-for-the-bfcl-bench` (system instructions exactly `Help the user with their
request.`; allows `mcp:bench-bridge.invalid/*` and the base profile's built-in tools with no ask);
WHEN vamd refuses the setting (not a bench build, BB-R3) it SHALL print that vamd line and
`use scripts/e2e/run.sh --firecracker --bench-bridge` and exit 2.
Proves: (Rust unit tests: `bench_slice.rs` `bridge_env_names_loopback_only`,
`a_default_vamd_refusal_exits_2` (a canned BB-R3 refusal line gives the exact two lines and exit 2);
end to end: the BB-R37 mock run)
Status: met

**BB-R31** WHEN the runner runs one case THE SYSTEM SHALL post `/control/case {id, turn: 0}`, refresh
the `bench` connection with `approveDrift: true`, send turn 0's user text as a new chat to the bench
agent and wait for the run to end; for each later turn it SHALL post `{id, turn: n}`, refresh again
when `toolsChanged`, and send that turn's text in the same thread, or BFCL's own text `I have updated
some more functions you can choose from. What about now?` for an empty turn; then post
`/control/grade` with the last reply. A real model's chat text SHALL be exactly the case's text
(BFCL's turn text) with nothing added.
Proves: (Rust unit test: `bench_slice.rs` `case_plan_for_multi_turn` (turn order, refresh points,
empty-turn text); `real_text_has_no_markers`; end to end: the BB-R37 mock run, whose multi-turn and
miss-function cases pass only if turns and refreshes are right)
Status: met

**BB-R32** WHEN a case ends THE SYSTEM SHALL give it exactly one `failureClass`: `bench` when the
bridge answered 5xx, was unreachable, the refresh failed, or the self-check failed; else `infra` when
a run of the case failed with a provider or gateway error (HTTP 402, 429 or 5xx) or timed out
before any model reply in that case, or vamd stopped; else `agent` (pass or fail by the grade; a run that timed out
after a model reply is `agent` with `timedOut: true`, a run that parked for approval is `agent` with
`ended: parked` and is cancelled); bench and infra cases SHALL count in fault counts only, never in
pass rates.
Proves: (Rust unit test: `bench_slice.rs` `failure_class_order` one case per rule, from recorded
events and bridge answers)
Status: met

**BB-R33** WHEN a bench fault happens THE SYSTEM SHALL restart the bridge (same port and bearer) before
the next case, once per fault; WHEN 3 cases in a row are `bench`, or 3 in a row are `infra` (a mix does
not count as a row), it SHALL start no new case, keep every line and row so far, mark the results
`stoppedAt: faults` and exit 4; the
`--max-usd` cap SHALL apply per case as for trials today (exit 3, `stoppedAt: cap`). A multi-turn case
counts once, with all its runs' spend.
Proves: (Rust unit tests: `bench_slice.rs` `three_faults_in_a_row_stop`, `faults_apart_do_not_stop`,
`a_bench_infra_mix_does_not_stop`, `cap_counts_a_case_once`, `exit_codes_are_distinct`)
Status: met

**BB-R34** WHEN a case ends THE SYSTEM SHALL append one JSON line to `<out>/bench-cases.jsonl` with
`slice`, `case`, `category`, `model`, `pass`, `failureClass`, `bfclError`, `expected` (max 500
chars), `calls` (bench calls in order, name + arguments, max 2,000 chars), `firstCallRight`,
`wrongTool`, `noCall`, `extraCalls`, `irrelevantCall`, `detours` (built-in tool names called before
the first bench call, or at all when none was made, leaving out `task_complete` and `find_tools`),
`replyHead` (first 300 chars of the last reply), `timedOut`, `ended`, `tokensIn`, `tokensCached`,
`tokensOut`, `usd` (summed over the case's runs from their receipts) and `runIds`; cut fields end in
`…`. After every case it SHALL also rewrite `<out>/bench-results.json` from the lines so far, so a job
stopped by the 5-hour limit still has its rows (design §8).
Proves: (Rust unit tests: `bench_slice.rs` `case_line_fields`, `detours_from_events`,
`long_fields_are_cut`, `results_rewritten_after_each_case`)
Status: met

**BB-R35** WHEN a slice run writes `bench-results.json` THE SYSTEM SHALL add `slice`, `sliceVersion`,
`bfclVersion`, `cases` (as asked) and `stoppedAt`, and SHALL write one row per (slice, category,
model) with `cases`, `agentCases`, `passes`, `passRate` (over agent cases; null with none),
`benchFaults`, `infraFaults`, counts of `firstCallRight`, `wrongTool`, `noCall`, `irrelevantCall`,
`timedOut`, cases with any detour, sum of `extraCalls`, and tokens and USD per case (over all cases
that ran, faults included, since they were paid for), plus a total row
per model (`category: all`) first; slice rows SHALL carry no pass^k, pass@k or `taskSetVersion`, and
`publishable` SHALL be false.
Proves: (Rust unit tests: `bench_slice.rs` `rows_group_by_category` (also with model `mock`),
`total_row_first`, `slice_results_never_publishable`)
Status: met

**BB-R36** WHEN `vam-e2e bench-merge` is given a slice run's `bench-results.json` THE SYSTEM SHALL
refuse it, before the generic publishable check, with exactly `bench-merge: slice results are not
merged into bench/results (cards come in BB3)` and exit 1.
Proves: (Rust unit test: `bench.rs` `merge_refuses_slice_results` asserts the exact message)
Status: met

### The free mock run

**BB-R37** WHEN `vam-e2e run --bench --slice bfcl --mock` runs with no `--cases` THE SYSTEM SHALL write
the BB-R28 scripts before vamd starts, run the first case of each slice category that has a script
(15 cases, one per category), pin the mock with each case's script id and step labels, and finish with
every case `agent` and passing, zero bench and infra faults, and exit 0; `--cases N` with `--mock`
SHALL run the first N slice cases that have a script.
Proves: (CI: a `bench.yml` dispatch with `mock=true`, `slices=bfcl` on the wave branch is green and its
log shows 15 passing case lines between the BB-R38 markers; Rust unit test: `bench_slice.rs`
`mock_subset_is_one_per_category`)
Status: met

### The bench job

**BB-R38** WHEN `bench.yml` is dispatched with the new input `slices: bfcl` THE SYSTEM SHALL install
Python's `bfcl-eval` from `e2e/public/requirements-bfcl.txt` with `--no-deps --require-hashes` into a
job venv, build the bench node with `scripts/e2e/run.sh --firecracker --bench-bridge` (`e2e-bin-bench`)
and use it for the vault step and the run, pass `--slice bfcl` (and no `--scenarios`, `-k` or `--grid`),
run the key grep over `bench-cases.jsonl` with the rest, then print the case lines between
`BENCH-CASES-JSONL-BEGIN` and `BENCH-CASES-JSONL-END` and the rows between the existing
`BENCH-RESULTS-JSON-BEGIN`/`-END` markers; the job summary SHALL show slice rows by category (pass
rate, faults, USD per case) instead of the task table; the Diagnostics and "Fail on a runner error"
steps SHALL treat exit 4 as a failure (warning text: stopped on faults) only after those lines are
printed.
WHEN `slices` is empty (the default) the job SHALL run exactly as today.
Proves: (CI: the BB-R37 mock dispatch; a mock dispatch with `slices` empty on the same branch stays
green with today's 20-pass result; script: `actionlint` clean in the `checks` job as today)
Status: met

**BB-R39** WHEN the Python tests change or the requirements file changes THE SYSTEM SHALL run
`python3 -I -m unittest discover -s e2e/public` in the `checks` job of `rust.yml` in a venv holding
only the hashed `bfcl-eval` wheel; and BB2 SHALL leave VAM routes, prompts, tools, profiles, release
builds and scenario runs without `--slice` unchanged.
Proves: (CI: the new checks step is green on the wave PR; review check: the wave PR's diff touches no
file under `proto/`, `crates/vam-orchestrator/src/`, `crates/vam-runtime/src/` or
`crates/vam-spec/src/`; `check-vamd-build.sh` (BB-R11) still passes)
Status: met

## Notes for the build

- Files: `e2e/public/bfcl_bridge.py` (stdlib `http.server` + `json`; one process, one case at a
  time), `e2e/public/make_bfcl_slice.py`, `e2e/public/bfcl-slice.yaml`,
  `e2e/public/requirements-bfcl.txt`, `e2e/public/test_bfcl_bridge.py` (stdlib `unittest`),
  `e2e/world/agent-for-the-bfcl-bench.yaml`, `crates/vam-e2e/src/bench_slice.rs`.
- Checked on 2026-12-18 in a clean venv (Python 3.13): `bfcl-eval` 2026.3.23 with `--no-deps` imports
  `multi_turn_checker` as is; `ast_checker` imports after the `model_config` stub; a simple_python and
  a multi_turn_base ground truth both grade as valid. `bfcl_eval.model_handler.utils` needs
  `tenacity` and `tree_sitter`, hence the port of `_cast_to_openai_type` (BB-R23).
  Wheel sha256: `3bb6dfa5f0c68ad403c9ec50b00db2bb3b4cc9b38ab1ff33f48fe30d853d3a0a`.
- BFCL keeps executed class instances in module globals keyed by model name and case id. Live
  execution uses model name `vam-bench-live` with a fresh key per case load; grading uses `vam-bench`
  and deletes its instances first, so grading never sees live state (BB-R25).
- Multi-turn calls arrive as MCP JSON arguments; turn them into BFCL call strings
  `name(k=repr(v), ...)` for `execute_multi_turn_func_call`, one call per step.
- A simple way to drive cases is to build one in-memory scenario per case (connector refresh step,
  chat steps with `thread` set to the case's thread, the bench agent) and reuse the engine's chat,
  receipt and cap code; the case is the trial.
- Lane wave PRs stay on the fast CI tier (no `lane=yes`); the end-to-end proof is the free `bench.yml`
  mock dispatch. Editing workflows forces workspace tests (planner rule); that is expected.
- Size M. Suggested waves: W0 tests first (Python tests, Rust unit tests failing for the right
  reason), W1 slice + bridge, W2 runner driver + world piece, W3 `bench.yml` + checks step, then the
  mock dispatch. Folding waves into one PR is fine (saves CI).

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-18 | BB-R38 | B | Roshan, with this spec (2026-12-19), question 1 | — | Design §13 puts `slices` and the Python install in BB3; BB2 needs them for its CI mock run, so they move to BB2. BB3 keeps `cases`, the card and the findings template. |
| 2026-12-18 | BB-R22 | B | Roshan, with this spec (2026-12-19), question 2 | — | Design §3 issue 4 says "plus a short pinned list the checker needs"; the check above shows none is needed, so the list is empty and two small pieces are stubbed or ported. |
| 2026-12-18 | BB-R23, BB-R28 | B | Roshan, with this spec (2026-12-19), question 3 | — | Design §6 lists `/control/case {id}`; multi-turn needs `turn` and `toolsChanged` on it. Mock runs need a `mock-scripts` command. Bench bridge only; no VAM route. |
| 2026-12-18 | BB-R21 | B | Roshan, with this spec (2026-12-19), question 4 | — | Not in the design: three eligibility rules for slice cases. |
| 2026-12-18 | BB-R33 | B | Roshan, with this spec (2026-12-19), question 5 | — | Design §8 says 3 faults in a row stop the job; this names exit code 4 and `stoppedAt: faults`. |
| 2026-12-18 | BB-R20, R26, R27, R30, R36, R37, R39 | A | Roshan, with this spec (2026-12-19) | — | Details the design leaves open, no product behaviour: round-robin order and `sliceVersion`; a ground-truth self-check at bridge start; `sliceVersion` in health; `VAM_E2E_BFCL_PYTHON` and the bench agent piece; `bench-merge` refuses slice results; a 15-case mock subset; the Python tests in the `checks` job. |
| 2026-12-19 | BB-R22 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | BFCL's `MathAPI` imports `mpmath` (only its `logarithm` uses it), so without it every case with that class fails to import. The bridge puts a small Decimal stand-in for `mpmath` in place, like the `model_config` stub, only when the package is missing; the model's and the ground truth's calls both run through it. No package is added. |
| 2026-12-19 | BB-R30 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | A connection's server id keeps its path (`vam-spec` permissions), so the bench agent allows `mcp:bench-bridge.invalid/mcp/*`; the spec wrote `mcp:bench-bridge.invalid/*`. Same tools. |
| 2026-12-19 | BB-R26, BB-R28 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | Ground-truth replay (self-check and mock scripts): a single-turn parameter the function doc does not declare is left out (BFCL data lists one in `parallel_multiple_26`), a required parameter whose only accepted value is `""` is sent as `""`, and a dict value takes each key's first accepted value. With these all 200 slice cases pass. |
| 2026-12-19 | BB-R38 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | A mock slice dispatch also fails its "Fail on a runner error" step when any case line is not an agent pass, so "green" means the 15 cases passed. |
| 2026-12-19 | BB-R23 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | vamd refuses an MCP tool whose name is a runtime builtin (`grep`, which BFCL's `GorillaFileSystem` has), so the bridge lists such a name as `<name>_tool` and records the call under its BFCL name again. The other way, leaving out the file system class, would drop a quarter of the multi-turn cases. The slice is unchanged. |
| 2026-12-19 | BB-R23 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | VAM carries tool arguments in a protobuf Struct, so an integer reaches the bridge as a float (`5` as `5.0`), and BFCL's checker counts that as a type error. Where the function doc says integer, the bridge records an integral float as an int. This is a VAM finding for the run-and-review thread (other MCP servers get `5.0` too), not a model error. |
| 2026-12-19 | BB-R28 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | BB2 wave PR | vamd lowercases a connection's tool names (`Weather_1_GetWeather` becomes `bench__weather_1_getweather`), so mock scripts name tools the same way. |
