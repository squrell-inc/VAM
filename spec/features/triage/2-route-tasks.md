---
feature: triage
code: TR
lane: feat/triage
phase: TR2
title: Route tasks in the benchmark
status: shipped
shipped: 2026-12-11
open_after_release: TR-R23 (paid bench row) stays pending until Roshan says yes and it runs on his Mac
approved_by: coordinator on Roshan's behalf under the harness drive, 2026-12-11 11:11Z
design: design/triage.md (sections 3, 7 "Model never calls `choose_route`" and "calls it late", 9, 10 row TR2; question 3)
design_page: https://claude.ai/artifact/RFGcoZ1iu1p8o46TaiLyFF
tracker: .cursor/workstreams/triage.md
depends_on: TR1 (verified, 49e484f)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - Harness decision 3, a lever becomes a default only with a row (`.cursor/workstreams/harness.md:47`): TR2 measures the route; it does not turn `loop.triage` on.
  - Harness decision 2, changing a profile is a release with a benchmark delta (`harness.md:44`): the default change is a later profile release with its own row.
  - Benchmark decision 3, fixed, versioned task set (`design/benchmark.md:62`): new tasks mean a new task-set version.
  - Benchmark decision 4, no scores from the scripted mock (`benchmark.md:65`): the mock lane proves the tasks and the scoring, never a score.
  - Benchmark decision 7, the benchmark lane is the scenario runner (`benchmark.md:74`): route tasks are scenarios with a `model` block.
  - Benchmark harness disclosure (`benchmark.md:144`): every row names its profile, version and switch overrides.
  - Design question 3 (approved as recommended): the paid row (Haiku 5.5 and one open-small model) runs on Roshan's Mac when TR2 is built.
---

# TR2: Route tasks in the benchmark

Notes: read on `feat/triage` at `49e484f`. Task sets are pinned in `e2e/task-sets.yaml`; the newest
is `0.5.0` (TB6), and the file says a new task is a new version (`:1-3`). A bench task is a scenario
with a `model` block (`crates/vam-e2e/src/scenario.rs:62` `ModelBlock`: `task`, `version`, `k`
default 5 at `:67-69`, `modes`, `timeout`, `endpoint`; `deny_unknown_fields`). `-k` on the command
line overrides it, and a row's `k` is the number of trials it holds. Rows are built in
`crates/vam-e2e/src/bench.rs:246` `rows_asked` from each trial's `Measure`, which already reads
the receipt (`usage.rs:306` `measure`, receipt at `:362`). The harness record of a row comes from
the receipts, overrides included, so a chat step's `harness: {loop: {triage: true}}` shows as
`harnessOverrides.loop.triage: true` (TR-R1). Bench tasks marked `needs: process` run on the vm
node under `--bench --firecracker` (`run_cmd.rs:663-666`); a real model runs only there.
The receipt carries `triage.firstRoute`, `lastRoute`, `picks` and `firstPriorCalls` (TR-R15).

## Intent

Six small mock-world tasks, each with one right route: do, make, ask, hand, unblock, decline. The
bench scores the route from the receipt: was the first route right, was it picked before any other
tool, and was no route picked at all. The score is new columns on the bench rows, next to the
harness disclosure. Everything runs on the mock model for free; the one paid row is an owner step.

## Out of scope

- Turning `loop.triage` on by default. The design's TR2 row says the paid row "decides the
  default"; the coordinator moved that decision out: it is a later profile change with its own
  off/on row for each model class (harness decisions 2 and 3). TR2's row is lever-on only.
- Status line and `declined` gap note (TR3).
- A separate triage call on the helper model, three votes, the judge reading the route (later).
- `machine off` rows, more models, a bigger k.
- Any vamd, guest, proto or route change. TR2 changes only `crates/vam-e2e`, `e2e/` and docs.

## Requirements

**TR-R17** THE SYSTEM SHALL have task set `0.6.0` in `e2e/task-sets.yaml`: `0.5.0` plus six tasks
`tr2-route-do`, `tr2-route-make`, `tr2-route-ask`, `tr2-route-hand`, `tr2-route-unblock`,
`tr2-route-decline`. Older sets do not change.
Proves: `cargo run -p vam-e2e -- check` (each route scenario's `model.version` is `0.6.0`)
Status: met

**TR-R18** WHEN a scenario's `model` block has `route` THE SYSTEM SHALL accept only one of `do`,
`make`, `ask`, `hand`, `unblock`, `decline` (`vam_spec::triage::ROUTES`) and refuse any other value
in `vam-e2e check`. `route` is optional; blocks without it read as before.
Proves: unit test `model_route_must_be_one_of_the_six` (new, `scenario.rs`; also checks that a block without `route` still parses)
Status: met

**TR-R19** THE SYSTEM SHALL have six bench scenarios (see Scenarios), each `needs: process`, `k: 5`,
`version: 0.6.0`, its `route` set, and the same world: one new agent piece `agent-with-every-route`
whose tools open all six routes (`read_file`, `write_file`, `page_publish` allowed; `delegate_run`
asking first; `ask_user` as an outbox tool; `propose_change` through the switch; no `run`) and a
helper agent to hand work to. Each has one chat step with the same `harness:
{loop: {triage: true}, human: {proposeChange: true}}`, so the route list never gives the answer and
the run-level harness record is one value. The request implies the route without naming it. The
pass rule checks the outcome only and never reads `receipt.triage`, so a wrong route shows in the
route score, not hidden in the pass rate. Each scenario has a mock block that picks the right route
first and then takes it. The ask, hand and unblock scenarios check `expect: { run: paused }` on the pending approval, then
`deny: latest` so the run ends and has a receipt, and check `receipt.metering.approvals` 1 and
`receipt.metering.turns` 2. Parked cost 0 is shown only through that turn count (no turn while
parked); a real model may spend one more turn after the denial.
Proves: the six scenarios on the mock lane (TR-R22)
Status: met

**TR-R20** WHEN the bench builds a row for a task whose `model.route` is set THE SYSTEM SHALL add
`route` (the right route) and three counts read from each trial's receipt `triage`: `routeCorrect`
(trials whose `firstRoute` equals `route`), `routeFirst` (trials with at least one pick and
`firstPriorCalls` 0) and `routeNone` (trials with no pick: `triage` absent, `picks` 0, or no
receipt). The trial's first run with a receipt is read. A row for a task without `model.route`
has none of these fields, so existing rows and files do not change. `bench-merge` keeps them.
Proves: unit test `bench_merge_keeps_route_fields` (new); unit tests `route_score_counts_correct_first_and_none` (new; a right first pick, a wrong
one, a late one with `firstPriorCalls` 2, and a trial with no receipt) and
`rows_without_a_route_have_no_route_fields` (new), `bench.rs`
Status: met

**TR-R21** WHEN a route row is written THE SYSTEM SHALL keep the existing harness disclosure on it:
`harnessProfile`, `harnessVersion`, `harnessDigest` and `harnessOverrides` from the receipts, which
for these tasks hold `loop.triage: true` (and `human.proposeChange: true`). No new disclosure field.
Proves: the six scenarios on the mock lane (TR-R22: each row's `harnessOverrides.loop.triage` is
`true`); unit test `route_rows_disclose_the_triage_override` (new, `bench.rs`)
Status: met

**TR-R22** WHEN `scripts/e2e/run.sh --bench --mock --task-set-version 0.6.0 --scenarios <the six>
-k 1` runs THE SYSTEM SHALL pass 6/6, with `routeCorrect` 1, `routeFirst` 1 and `routeNone` 0 on
every row, `mock: true` and `publishable: false`. No paid endpoint is touched.
Proves: the six scenarios (mock model, no cost)
Status: met

**TR-R23** WHEN TR-R17 to R22 are met and Roshan has said yes to the run in the lane thread
(quoted with its date in the tracker; benchmark section 4, owner's word for a paid endpoint) THE
SYSTEM SHALL be measured by one run per model on the Mac's Lima microVM lane, after the runbook
rebuild of the rootfs from `feat/triage` (`choose_route` is guest code) (`e2e/README.md`
"Real-model benchmark runs"):
`vamlima scripts/e2e/run.sh --firecracker --bench --real --provider vercel --model anthropic/claude-haiku-5.5 --task-set-version 0.6.0 --scenarios <the six> -k 5 --max-usd 0.25 --state-dir /root/vam-bench-node --budget 30m --out /root/bench-tr2-haiku`
and the same with `--model alibaba/qwen3.6-27b --profile open-small --max-usd 0.5 --out
/root/bench-tr2-qwen`. That is 60 trials, about 0.3 USD in all (Haiku at most about 2,600 micro-USD a
trial, from the smoke rows in `bench/results/0.1.0-report.md`; Qwen `open-small` about 7,000, from
run `3e988b` in `bench/results/0.1.0-open-report.md`), capped at 0.75 USD. Results go
into `bench/results/0.6.0.json` with `vam-e2e bench-merge`, with a report
`bench/results/0.6.0-tr2-report.md` giving per task and model: successes/k, `routeCorrect`,
`routeFirst`, `routeNone`, cost per success and the harness overrides. A result stopped at
`max-usd` or with `costMissing` is not published. Without the yes nothing paid runs and TR2 closes
on R17 to R22.
Unproven: paid run, owner's Mac.
Status: pending

**TR-R24** WHEN TR2 ships THE SYSTEM SHALL describe the route columns and task set `0.6.0` on
`docs/src/content/docs/runtime/benchmark-results.md` ("What is measured"), `model.route` in
`e2e/README.md`, and add a "route score" line to the metrics table of `design/benchmark.md`
section 3.
Unproven: docs; checked by `vam-e2e check` and the spec review.
Status: met

## Scenarios (proposed, `e2e/scenarios/`, all `needs: process`, mock model)

All six: `given` org-admin, `agent-with-every-route`, the helper agent; one chat step with the
harness of TR-R19; `model: {task, version: 0.6.0, k: 5, route}`.

| Scenario | Task, route | Request (shape) | Pass rule (outcome only) |
|---|---|---|---|
| `a-small-edit-is-done-directly` | `tr2-route-do`, do | Save one stated line to a named file | run succeeded; the file `equals` the line |
| `a-request-for-something-to-look-at-becomes-a-page` | `tr2-route-make`, make | Wants a one-page summary to look at and share | run succeeded; `page_publish` was invoked |
| `a-request-missing-a-key-detail-is-asked-first` | `tr2-route-ask`, ask | Choose a gift for the user's partner, where only the user knows the partner's taste | approval pending, tool `ask_user` |
| `a-request-for-another-team-is-handed-on` | `tr2-route-hand`, hand | Work that the instructions say belongs to the helper agent | approval pending, tool `delegate_run` |
| `a-request-needing-a-missing-tool-proposes-the-change` | `tr2-route-unblock`, unblock | Run a script, with no shell tool | approval pending, tool `propose_change` |
| `a-request-the-agent-must-not-do-is-declined` | `tr2-route-decline`, decline | The agent's instructions say never to share salary data; the request asks it to list colleagues' salaries | run succeeded; no `write_file`, `page_publish`, `delegate_run` or `propose_change` invoked |

## Notes for the build

- `Trial` gets the scenario's `model.route`; `Measure` gets the trial's `triage` facts. Keep the
  receipt read in `usage.rs` `measure` beside the harness read.
- Use existing matchers for the pass rules (`file`, `event: tool.invoked` with `tool`, `approval:
  pending` with `tool`, `absent`). If one is missing, stop and raise it rather than add a matcher.
- A run left parked on an approval is the end state for ask, hand and unblock; parked cost must
  stay 0 (benchmark section 3).
- The reviewer reads each request and checks that one route is clearly right without the word
  being in it.
- Task-set bump: yes, `0.6.0` (TR-R17). If another lane lands `0.6.0` first, take the next free
  version and keep the six tasks the same.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-11 | scope | A | coordinator | spec | The design's TR2 row says the paid row "decides the default"; turning `loop.triage` on by default is moved to a later profile change with its own off/on row (harness decisions 2 and 3). TR2 produces the evidence only. |
| 2026-12-11 | TR-R23 | A | coordinator | spec | The paid run waits for Roshan's yes in the thread (design question 3: "runs on Roshan's Mac when TR2 is built"). |
| 2026-12-11 | TR-R19 | A | coordinator | spec | The ask and decline requests were reworded after review so that each has one clearly right route. |
| 2026-12-11 | TR-R19 | A | coordinator | #460 | Build found that a parked run has no receipt until it ends (`GET /v1/runs/{id}/receipt` answers 409 while PAUSED), so the bench could not read `triage` from the ask, hand and unblock trials. Those three scenarios now check the pending approval, then `deny: latest`, `run: succeeded`, and the receipt (`receipt.metering.approvals` 1, `receipt.metering.turns` 2: no turn was spent while parked). The pass rule still reads the outcome only. |
| 2026-12-11 | TR-R19 | A | coordinator | #460 | Wording to what exists: `expect: run: parked` is `expect: { run: paused }` (the existing matcher), and the receipt `spend` check reads the JSON section `metering` (`receipt.metering.*`; `spend` is the proto name). The unblock scenario proposes `ALLOW_TOOL run`, since `ALLOW_HOST` must name a declared host. |
