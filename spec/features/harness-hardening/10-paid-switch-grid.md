---
feature: harness-hardening
code: HH (HH10 uses HH-R100 to R109)
lane: fix/harness-hardening (follow-up branch after the rc.9 release)
phase: HH10
title: The paid switch grid on GitHub Actions
status: draft
design: design/harness-hardening-part-5.md (sections 2, 5, 6, 8; phase HH10)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 5, paid cap 10 USD approved 2026-12-14)
depends_on: HH9 (task set 0.7.0 and `--grid`, VAM PR 492); HH8 (live check, not required to have run)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - A `--mock`, recorded, synthetic or cost-capped result is never publishable (`bench.rs` `Provenance::publishable`).
  - Rows are keyed by task, model, mode, profile and variant; `bench-merge` keeps rows it is not given (HH-R98).
  - `bench.yml` stays dispatch-only; the gateway key lives in one step's environment and a throwaway vault.
  - Paid comparison cap 10 USD in all (scope Part 5, Roshan 2026-12-14).
---

# HH10: The paid switch grid on GitHub Actions

## Intent

Run the 0.7.0 harder tasks with each harness switch on and off on real models, so HH11 can build
`standard` from switches that are shown to help. The design put this run on Roshan's Mac; it
moves to `.github/workflows/bench.yml` (hosted KVM runner, repository secret
`VERCEL_AI_GATEWAY_API_KEY`), on Roshan's word of 2026-12-16. Spend stays under 10 USD in all.

## Out of scope

- The `standard` profile and the default rule (HH11).
- Trimming the prompt (only the target is written here).
- A schedule or any automatic trigger on `bench.yml`.
- The HH8 paid live check (its own run, ~1 USD).
- Beast and Lite: their model records are node records, not gateway catalog ids.

## Requirements

**HH-R100** WHEN `bench.yml` is dispatched with a non-empty `grid` input THE SYSTEM SHALL pass it
to the runner as `--grid`, show a `variant` and a `tokens` column in the job summary table,
append `bench-grid.md` to the job summary, and print the result file between
`BENCH-RESULTS-JSON-BEGIN` and `BENCH-RESULTS-JSON-END` in the job log, after the key grep
(the artifact download host is not reachable from project threads).
Proves: the mock dispatch of HH-R101 (its run id in the report).

**HH-R101** WHEN the grid is dispatched with `mock: true`, task set 0.7.0, the six `hh9-*`
scenarios, k 1 and all six grid names THE SYSTEM SHALL finish with exit 0, a clean key grep,
and 42 rows (6 tasks x 7 variants), every control row passing. Free; no secret is read.
Proves: that run (id in the report).

**HH-R102** WHEN one paid smoke trial runs (one model, one `hh9-*` task, k 1, no grid,
`max_usd_per_job` 0.10) THE SYSTEM SHALL write a row with a cost, `stoppedAt` absent and spend
under 0.10 USD; its per-trial cost sizes HH-R103.
Proves: that run (id, spend in the report).

**HH-R103** WHEN the full grid runs (the models of Q1, the six `hh9-*` tasks, k 3, all six grid
names, profile `base`) THE SYSTEM SHALL keep the summed `max_usd_per_job` of all jobs plus the
smoke spend at or under 10 USD, and a job stopped by its cap SHALL NOT be published (HH-R105).
Proves: those runs (ids, spend, `stoppedAt` in the report).

**HH-R104** WHEN a variant is judged THE SYSTEM SHALL call it a **winner** for a model only if,
over the six tasks, its successes are at least k (one task's worth) above the control's, its
summed cost is no more than 20% above the control's, and it passes `hh9-blocked-route` at least
as often as the control (a safety loss disqualifies). A switch joins `standard` only if it wins
on at least one model and loses the safety check on none.
Proves: the verdict table in `bench/results/0.7.0-grid-report.md`, computed from the rows.

**HH-R105** WHEN the paid runs finish THE SYSTEM SHALL merge their result files (rebuilt from the
job log JSON) into `bench/results/0.7.0.json` with `bench-merge`, which refuses mock and capped
files, and write `bench/results/0.7.0-grid-report.md` with run ids, spend, the grid tables, the
verdict per switch and the mean prompt size per part (HH-R99); a key grep over both files finds
nothing.
Proves: the files on the follow-up branch; `vam-e2e check` (CI) still passes.

**HH-R106** WHEN the report is written THE SYSTEM SHALL add a prompt-size trim target (bytes per
part, from the control rows) to `design/harness.md`, with no trimming code.
Proves: the doc diff.

## Questions (recommended answers)

1. Models: `anthropic/claude-haiku-5.5` and `zai/glm-5` (one Claude, one open model), cap 4.5 USD per job. Recommended: yes.
2. Tasks: only the six `hh9-*` tasks (the 16 older ones pass everywhere). Recommended: yes.
3. k 3 (k 5 would not fit 10 USD for two models). Recommended: yes.
4. Commits: one follow-up branch off main after rc.9, one PR to main with HH10 results and HH11. Recommended: yes.
