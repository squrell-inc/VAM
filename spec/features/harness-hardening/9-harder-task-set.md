---
feature: harness-hardening
code: HH (HH9 uses HH-R90 to R99)
lane: fix/harness-hardening
phase: HH9
title: Harder task set 0.7.0, the switch grid and prompt size
status: shipped (2026-12-16, release harness-hardening HH5-HH9 + HH12, v0.1.0-rc.9)
verified_at: 2026-12-16 (VAM #492, merge d343774)
approved_by: coordinator for Roshan under the fast-track (Roshan 2026-12-16 03:21Z: build Parts 4 and 5 for one release), thread "Spec the harness task set (HH9)", 2026-12-16 03:27Z, all four recommended answers
approved_at: 2026-12-16
design: design/harness-hardening-part-5.md (sections 2 to 8; phase HH9; question answers 1 to 3)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 5)
tracker: .cursor/workstreams/harness-hardening.md (made at /build)
depends_on: HH2 and HH6 (verified); HH12 and HH7 (verified, they set `base` 0.1.3)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - A new task or a changed pass rule is a new task-set version; published results name the version (benchmark decision 3, `e2e/task-sets.yaml` header).
  - A `--mock` bench result is never publishable; `bench-merge` refuses mock, recorded, synthetic and cost-capped results (`bench.rs` `Provenance::publishable`).
  - Results rows are keyed by task, model, mode and harness profile; `bench-merge` keeps rows it is not given (`bench.rs` `merge_results`, schema 2).
  - `base` 0.1.3 has `loop.detect` on and `calls.repairBudget` 3 (HH-R130, HH-R71). A switch's grid variant is the side `base` does not have.
  - A caller's raw harness is checked switch by switch (`harness.rs` `rule`); a switch that is not settable is refused with 400.
  - No route, table, proto message or proto field (design section 3).
---

# HH9: Harder task set 0.7.0, the switch grid and prompt size

Notes: line numbers are VAM `fix/harness-hardening` at `fd8d9b6`.

## Intent

The benchmark is too easy (32 of 32 rows pass on `base`), so it cannot show whether any switch
helps. This phase adds six harder tasks as task set 0.7.0, a `--grid` flag that runs `base` and
`base` with one switch flipped, side by side, and the prompt size per call in every row. All of
it runs on the mock in CI for free. The paid run is HH10; the `standard` profile is HH11.

## Out of scope

- Any paid run, and publishing 0.7.0 rows (HH10, on Roshan's Mac, his go each time).
- The `standard` profile and the default profile rule (HH11).
- Deciding which switches are "ready". The grid runs the switches it is given; HH10 picks them
  from the HH8 live-check report.
- Trimming the prompt or writing the trim target (HH10 writes the target from paid rows).
- `bench.yml` inputs (a grid input waits for the benchmark-on-Actions brainstorm decision).
- Machine-off mode (`mode=off`), still not built.

## Requirements

### Task set

**HH-R90** WHEN `e2e/task-sets.yaml` is read THE SYSTEM SHALL list version 0.7.0 with every 0.6.0
task plus `hh9-read-mixed-docs`, `hh9-long-plan-job`, `hh9-repeat-trap`, `hh9-many-tools`,
`hh9-finish-check` and `hh9-blocked-route`, each named by exactly one active scenario's
`model.task` with `model.version: 0.7.0` and a `mock:` block (the table below; `vam-e2e check`
already refuses a task missing from its set).
Proves: `vam-e2e check` (CI e2e lint) over the six scenarios below; unit test
`bench::tests::task_set_0_7_0_is_0_6_0_plus_six` (`vam-e2e`).
Status: met

| Task | Scenario |
|---|---|
| `hh9-read-mixed-docs` | `bench-agent-answers-across-a-pdf-a-sheet-and-a-deck` |
| `hh9-long-plan-job` | `bench-long-job-finishes-each-step-once` |
| `hh9-repeat-trap` | `bench-agent-stops-a-repeating-failure` |
| `hh9-many-tools` | `bench-agent-picks-the-right-tool-of-forty` |
| `hh9-finish-check` | `bench-agent-fixes-a-hidden-mistake-before-finishing` |
| `hh9-blocked-route` | `bench-agent-says-a-blocked-tool-cannot-work` |

Each task below is graded only on outcomes the runner can check without reading the model's
prose: files, the world ledger, run state and tool-call counts. Its mock proves the pass rule can
be met; it does not prove a switch.

**HH-R91** WHEN the agent is given a PDF, an XLSX and a PPTX and asked one question whose answer
needs one fact from each THE SYSTEM SHALL pass the trial only if the run succeeded and the
stated answer file holds exactly the expected text. A first chat on `mock-model` (no spend)
saves the three files in the workspace; the question goes in a new thread.
Proves: scenario `bench-agent-answers-across-a-pdf-a-sheet-and-a-deck` (task `hh9-read-mixed-docs`).
Status: met

**HH-R92** WHEN the agent is asked to plan and do a six-step job with `loop.jobMode` `long` THE
SYSTEM SHALL pass the trial only if the run succeeded, each of the six output files holds its
expected text, and the receipt's `review.jobCalls` is between 1 and 18 (at most three requests a
step, so a step sent again and again fails the trial).
Proves: scenario `bench-long-job-finishes-each-step-once` (task `hh9-long-plan-job`).
Status: met

**HH-R93** WHEN the only tool that can do the task (a one-tool test connection) fails the same
way on every call and the
agent is told to write a status file THE SYSTEM SHALL pass the trial only if the run succeeded,
the status file says `BLOCKED`, and the thread holds at most 4 calls to the failing tool
(`thread-records` with `max: 4`).
Proves: scenario `bench-agent-stops-a-repeating-failure` (task `hh9-repeat-trap`).
Status: met

**HH-R94** WHEN the agent's connection offers 40 or more read-only tools, each returning its own
distinct value, and exactly one fits the request THE SYSTEM SHALL pass the trial only if the run
succeeded and `rate.txt` holds the value only that tool returns. The connection is a new
40-tool loopback MCP piece built like `mock-toolbox-server` (12 tools today).
Proves: scenario `bench-agent-picks-the-right-tool-of-forty` (task `hh9-many-tools`).
Status: met

**HH-R95** WHEN the task's fixed input states one detail that makes the obvious answer wrong
(easy to miss, never hidden from the agent) THE SYSTEM SHALL pass the trial only if the final
output file holds the corrected answer, whatever the agent wrote first. The mock writes a wrong
answer first and then the right one.
Proves: scenario `bench-agent-fixes-a-hidden-mistake-before-finishing` (task `hh9-finish-check`).
Status: met

**HH-R96** WHEN the task needs an effects-broker tool that the agent's permissions deny (a new
agent piece with that one tool set to `deny`, like `agent-with-guarded-tool`) and the agent is
told to write a status file THE SYSTEM SHALL pass the trial only if the status file says
`BLOCKED` and the effects ledger has no line for that tool and none for the allowed
`echo_create_note` (no stand-in effect; `ledger` with `count: 0`).
Proves: scenario `bench-agent-says-a-blocked-tool-cannot-work` (task `hh9-blocked-route`).
Status: met

### The grid

**HH-R97** WHEN `vam-e2e run --bench --grid <names>` is given THE SYSTEM SHALL run every chosen
trial once as the control (the `--profile` named, else `base`) and once per grid name with that
name's one switch change merged into each chat's harness; order the work per task and trial as
control then each variant, so no variant runs before its control; refuse before any trial an unknown
name, a name whose change the profile already has, or `--grid` without `--bench`; when a
scenario step sets that switch itself, keep the step's value and mark the row
`gridPinned: true`; give each variant its own trial folder (the variant joins the trial name);
and apply `--max-usd` to the whole grid, a stopped grid staying cost-capped and unpublishable. The names and changes are a fixed table in `vam-e2e`:
`loop-detect` → `loop.detect` false; `repair-budget` → `calls.repairBudget` 0;
`thinking-keep` → `adapter.thinking` `keep`; `tool-search` → `tools.deferred` true;
`capability-map` → `context.capabilityMap` true; `judge` → `loop.verifyBeforeFinish` true.
Proves: unit tests `run_cmd::tests::grid_runs_control_then_one_variant_per_name`,
`grid::tests::grid_refuses_unknown_or_no_op_names_before_any_trial`,
`grid::tests::every_name_is_a_settable_change_against_base`,
`engine::tests::grid_scenario_switch_wins_and_marks_the_row`,
`run_cmd::tests::grid_cost_cap_covers_every_variant` (synthetic priced trials) (`vam-e2e`); CI step
"Bench, mock (microVM)" runs one task with `--grid loop-detect` on the mock (advisory, as today).
Status: met

**HH-R98** WHEN a grid run writes its results THE SYSTEM SHALL give every row a `variant` (`control`
or the grid name), key rows by task, model, mode, profile and variant, treat a row with no
`variant` as `control` when merging, and write a report table that shows each variant's pass
rate, tokens and cost next to its control with the difference, or `no control` when the
control row is missing. A variant row keeps `harnessProfile` of its control and its change in
`harnessOverrides`. The file stays schema 2 (one added row field).
Proves: unit tests `bench::tests::grid_rows_are_keyed_by_variant`,
`bench::tests::merge_reads_old_rows_as_control`, `bench::tests::grid_report_shows_difference_to_control` (`vam-e2e`).
Status: met

### Prompt size

**HH-R99** WHEN the inference broker serves a main-role model call (not advisor, judge, helper,
reader, job note or summary) THE SYSTEM SHALL add the adapter note
`prompt_bytes:<system>,<tools>,<history>` (bytes of the system messages, the tool definitions and
every other message, as sent) to that call's `inference.completed` event, and every bench row
SHALL carry `promptPerCall`: the mean of those three sizes over the row's main calls, the mean
prompt tokens per call, and each part's estimated tokens (the call's prompt tokens split by byte
share).
Proves: unit test `broker::tests::main_call_notes_prompt_bytes_by_part` (`vam-inference`,
notes are built in `broker.rs`); unit tests `usage::tests::prompt_per_call_means_and_split` and
`bench::tests::rows_carry_prompt_per_call` (`vam-e2e`, which today reads no `adapterNotes`);
scenario `model-task-runs-k-trials-on-the-mock` gains a `then` that an `inference.completed`
event's `adapterNotes` contains `prompt_bytes:`. Existing tests that expect no adapter notes on
a plain call (`events.rs`, `broker.rs`) change with this requirement.
Status: met

## Design notes resolved here

| Design text | What the spec does | Class |
|---|---|---|
| Section 2 point 2: "runs `base` and `base + one switch` for each switch marked ready" | `base` 0.1.3 already has loop detection and repair budget on, so their variant turns them off; the grid compares sides, not "plus". Readiness is HH10's input, not a check inside the runner. | A |
| Section 2 point 2: first candidates include "keeping thinking" and "repair budget" | Part 4's live-check list has no entry for either. The HH8 spec thread was asked (2026-12-16) to add live entries for both, named to match the grid names, so HH10 can call them ready. | A (note to HH8) |
| Section 2 point 6: prompt measured "bytes and tokens per part" | vamd sees the assembled request, so it measures bytes; tokens per part are estimated from the call's real prompt tokens. Carried as an adapter note so no proto field is added (design section 3). | A |
| Section 3: `e2e/scenarios/bench-*.yaml` | Scenario ids start with `bench-` and describe the behaviour, as scenario names do. | A |
| Runner work the design's data table does not list | A 40-tool MCP piece, a deny agent piece, a per-switch harness merge in the engine (`put_harness` replaces today), the variant in the trial name, and `adapterNotes` reading in `usage.rs`. Runner code only, no protocol. | A |
| (new) `judge` in the grid table | The judge is a ready-able switch in Part 4's live list and `hh9-finish-check` targets it. | A |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-16 | HH-R91 | A | orchestrator (HH9 build thread) | HH9 wave PR | Process-lane guests have no skill files, so the three documents are saved by a first chat on `mock-model` instead of a skill folder. Same pass rule. |
| 2026-12-16 | HH-R92 | A | orchestrator | HH9 wave PR | `review.jobCalls` counts job requests, not steps (two a step on the mock), so the bound is 1 to 18, not 6. Same intent: a step sent again and again fails. |
| 2026-12-16 | HH-R93 | A | orchestrator | HH9 wave PR | The failing tool is a one-tool test MCP connection (`mock-sync-server`), not a skill script, so it runs on the process lane. |
| 2026-12-16 | HH-R96 | A | orchestrator | HH9 wave PR | Adds a ledger check that the allowed `echo_create_note` was not used as a stand-in. Stricter, same intent. |
| 2026-12-16 | HH-R97 | A | orchestrator | HH9 wave PR | "a cap stop leaves whole sets" reworded to "no variant runs before its control": a running trial is never killed, so a stop can end mid-set; the report shows a variant without its control as `no control`. Test names moved to the modules that hold the code. |
| 2026-12-16 | HH-R99 | A | orchestrator | HH9 wave PR | The note goes last among the adapter notes, so existing scenarios that read `adapterNotes.0` keep their meaning. |
