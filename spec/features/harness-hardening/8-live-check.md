---
feature: harness-hardening
code: HH (HH8 uses HH-R140 to R159)
lane: fix/harness-hardening
phase: HH8
title: Live check with a real model
status: shipped (2026-12-16, release harness-hardening HH5-HH9 + HH12, v0.1.0-rc.9)
approved_by: coordinator for Roshan (fast-track; Roshan asked to build Parts 4 and 5 for one release, 2026-12-16 03:21Z), 2026-12-16 03:29Z, recorded replies kept as reference only (question 1, option A); no default model (question 2)
approved_at: 2026-12-16
verified_at: 2026-12-16 (VAM PR 491 merged into fix/harness-hardening, 87cff73; all HH-R140 to R154 met)
design: design/harness-hardening-part-4.md (all sections; question answers 1 to 3)
scope: https://claude.ai/artifact/PZcaSRXidVW2svVd5Zq9RE (Part 4)
tracker: this file
depends_on: HH5 (node check, verified), HH7 (run token ceiling, verified)
new_routes: []
changed_routes: []
new_protocol:
  - "Dev tooling only, as the design lists it: `scripts/live-check.sh`, `vam-e2e run --live`, `e2e/live-checks.yaml`, the report `bench/live/<version>.json`. No route, table, event, proto or receipt field."
locked_decisions_relied_on:
  - "S5: a process-mode node serves the mock model only; a real model runs only on the microVM lane (`--firecracker`), behind the bench gates (catalog, `--real`, guestMode vm, org secret present; the runner never reads a key)."
  - "Bench cost rule: a trial's cost is the maker's list price read from the run's own receipt and events (`usage.rs`); a trial with calls and no cost is `cost-missing`; under the mock 1 micro-USD per token. A mock, recorded or capped result is never published (`bench-merge`)."
  - "design/scenarios.md section 15: record and replay of real model traffic is rejected (every prompt change breaks it). Mocks are content-matched rules. See question 1."
  - "HH7: `loop.maxRunTokens` stops a run cleanly at its ceiling, before the provider is called (HH-R73)."
  - "HH5: `vam node check --json` exits 1 when a needed row is not working (HH-R53), and prints exactly one JSON document."
  - "Release scan: `.gitleaks.toml` (check 5) and the minted-key pattern `vam_sk_(dev_)?` + 64 hex (check 3) in `scripts/release/scan.sh` are the repo's content secret scan; `scripts/refused-names.txt` is file names only, so it cannot scan recorded replies."
  - "Base 0.1.3 already has `loop.detect` on and `calls.repairBudget` 3 (HH12, HH7)."
  - "Paid runs need Roshan's word each time; about 1 USD per release is approved (scope, 2026-12-14 19:14Z)."
---

# HH8: Live check with a real model

## Intent

Most harness switches were only tested with the mock model. This phase adds a live check: each
switch runs once with a real model on a node built from the release kit, before a release, under a
1 USD cap. It writes a report that lists which switches are ready and which stay experimental.
This phase builds and proves it for free on the mock; the first paid run is on Roshan's Mac, on his
word.

## Out of scope

- Running it in CI or on a schedule (design answer 1: manual step before a release).
- Any paid run by a thread. The first paid run waits for Roshan's Mac and his go.
- Turning recorded replies into mocks automatically (question 1; option A).
- Changing any default because of a result (HH11 does that from the HH10 grid).
- New harder tasks and the on/off grid (HH9, HH10).
- Calling `GET /v1/node/model-usage` (it needs `brokers:admin`; the cap uses each run's own reads).
- Any change to vamd, the guest, routes, the receipt or the release workflow.

## Entries

`e2e/live-checks.yaml`, in this order. Switch names match the HH9 grid names, so HH10 can join
readiness to the grid with no mapping. Scenarios marked new are added by this phase, `needs:
process`, with a `mock` block so they pass free in CI smoke; their `then` checks only outcomes
any capable model can reach (files, run state, receipt counts), never a model's wording.

| switch | scenario | harness the entry sends | evidence (receipt paths, must be present and not 0/false/empty) |
|---|---|---|---|
| job-mode | `planned-task-finishes-every-step` | `loop.jobMode: long` | `receipt.review.jobCalls` |
| loop-detect | `tool-call-first-try-saves-a-draft` | `loop.detect: true` (as base) | none: proves no false stop |
| repair-budget | `tool-call-first-try-saves-a-draft` | `calls.repairBudget: 3` (as base) | none: proves no false stop |
| thinking-keep | `claude-thinking-survives-a-real-tool-loop` | `adapter.thinking: keep` | none (its `then` checks no `thinking_dropped`) |
| tool-search | new `live-tool-search-finds-a-held-back-tool` | `tools.deferred: true` | none (its `then` checks the held-back tool was called) |
| capability-map | new `live-capability-map-says-what-is-not-here` | `context.capabilityMap: true` | `receipt.harness.overrides.context.capabilityMap` |
| judge | new `live-judge-checks-a-written-report` | `loop.verifyBeforeFinish: true` | `receipt.review.judgeCalls`, `receipt.review.judgeVerdict` |
| advisor | new `live-advisor-helps-after-a-repeated-error` | `loop.escalate: true`, `loop.detect: true` | `receipt.review.advisorCalls` |
| triage | new `live-triage-routes-a-plain-request` | `loop.triage: true` | `receipt.triage.picks` |
| document-reader | new `live-reads-a-pdf-and-a-spreadsheet` | none (the kit's reader) | none (its `then` checks the answer file) |

An evidence item is a path (present and not 0, false, `""`, `[]` or null) or `path != value`
(also present). The judge entry uses `receipt.review.judgeVerdict != error`. Evidence paths are
fixed in wave 0 against a mock run; a path change there is class A. Wave 0 also checks that the
job-mode mock still passes with `loop.jobMode: long` merged, and that the tool-search toolbox
piece is reachable from the vm node; if it is not, that entry moves to another held-back tool
source (class A).

The new advisor scenario uses a new world piece, `agent-with-a-live-advisor`, whose
`modelRoles.advisor` is `{{advisorModel}}`; existing pieces are not changed.

The script has no default model: `--model` is required. The runbook names `vmc/squrl-beast`
(design answer 2) once its model record exists on the node, else the node's main model.

## Requirements

### The list

**HH-R140** WHEN `vam-e2e check` runs THE SYSTEM SHALL read `e2e/live-checks.yaml`
(`version: 1`, `entries: [{switch, scenario, harness, evidence}]`, `evidence` optional) and report
an error, naming the entry, for: a `switch` that is repeated or not lower-case words joined by
hyphens; a `scenario` that is not in the catalog or is retired; a `harness` the raw-harness rules
refuse (the same message vamd gives); and an `evidence` item that does not start with `receipt.`
or is not `path` or `path != value`. A listed scenario needs no `model` block.
Proves: Unproven (unit tests in `vam-e2e` `live.rs`: `a_bad_live_list_names_each_problem`, `the_shipped_live_list_is_clean`)
Status: met

**HH-R141** WHEN the repository ships THE SYSTEM SHALL hold the ten entries of the Entries table,
in that order, and each new scenario SHALL be active and pass on the mock.
Proves: live-tool-search-finds-a-held-back-tool, live-capability-map-says-what-is-not-here, live-judge-checks-a-written-report, live-advisor-helps-after-a-repeated-error, live-triage-routes-a-plain-request, live-reads-a-pdf-and-a-spreadsheet; Unproven (unit test `the_live_list_has_the_ten_switches`)
Status: met

### The runner

**HH-R142** WHEN `vam-e2e run --live [FILE]` runs (default `e2e/live-checks.yaml`) THE SYSTEM
SHALL run each entry once, in file order (only the named ones with `--only a,b`), as its scenario
with the entry's `harness` merged into every chat step's `harness` (the entry wins on the same
switch) and `loop.maxRunTokens: 200000` added when neither sets it; it SHALL refuse with exit 2,
before any node starts, `--live` together with `--bench`, `--smoke`, `--tags`, `--all`,
`--scenarios` or `-k`, and an `--only` name that is not in the list.
Proves: Unproven (unit tests `live.rs`: `entry_harness_wins_and_the_ceiling_is_added`, `live_refuses_other_selectors`, `an_unknown_only_name_is_refused`)
Status: met

**HH-R143** WHEN `--live` names a model other than `mock-model` THE SYSTEM SHALL apply the bench
gates in the bench order (catalog, `--real`, `--firecracker`, guestMode vm, org secret present)
and refuse with exit 2 before any entry starts; a real `--live` run also needs `--state-dir`
(the provider key is in that node's vault, as for bench). WHEN `--live` runs THE SYSTEM SHALL run
each listed scenario on the lane's node whatever its `needs` (the vm node with `--firecracker`,
the process node otherwise, extending today's bench-task exemption in `run_cmd.rs`), and with
`--mock` SHALL use the scenarios' `mock` blocks. `--out` defaults to `target/e2e/<run tag>` as
today.
Proves: Unproven (unit tests `live.rs`: `live_real_takes_the_bench_gates`, `live_runs_listed_scenarios_on_the_vm_node`)
Status: met

**HH-R144** WHEN a world piece names `{{advisorModel}}` THE SYSTEM SHALL fill it with
`--advisor-model` on a real `--live` run and with `claude-sonnet-5-5` otherwise (the mock serves
it), add that model to the node's allowed models where the engine already adds the run's pinned
model, and refuse with exit 2 an
`--advisor-model` equal to `--model` or failing the catalog or secret gate; WHEN a real `--live`
run has no `--advisor-model` THE SYSTEM SHALL mark the `advisor` entry `skipped` with reason
`needs --advisor-model` and start nothing for it.
Proves: live-advisor-helps-after-a-repeated-error (mock fill); Unproven (unit tests `live.rs`: `advisor_entry_is_skipped_without_the_flag`, `advisor_model_must_differ`)
Status: met

**HH-R145** WHEN an entry ends THE SYSTEM SHALL give it one result: `pass` when every `then`
step passed and every `evidence` item holds on the scenario's last run receipt; `error` when the
scenario failed and none of its model calls completed (no `inference.completed` with usage), the
case of an endpoint that is down (a failure after at least one completed call is `fail`, on
purpose); else `fail`, with the first failing step or evidence item as its reason. Entries not
started after a stop are `not_run`; the advisor entry without `--advisor-model` is `skipped`
(HH-R144). Two entries on the same scenario are two runs, each with its own `runIds` and cost.
Proves: Unproven (unit tests `live.rs`: `results_follow_then_and_evidence`, `no_completed_call_is_error_not_fail`)
Status: met

**HH-R146** WHEN an entry is about to start THE SYSTEM SHALL compare the sum of the earlier
entries' cost (the bench cost rule: each run's receipt and events, read with the runner's own key)
with `--max-usd` (default 1 on a real run), and at or over it SHALL start no further entry, write
the report with `stoppedAt: "max-usd"`, and exit 3; an entry with model calls and no known cost
stops the run the same way with `stoppedAt: "cost-missing"`. A running entry is never killed: the
cap is checked only between entries, so a run can pass the cap by at most one entry, which its run
ceiling (HH-R142) bounds. Under `--mock` cost is 1 micro-USD per token and the same default
of 1 applies. The runner SHALL NOT call
`GET /v1/node/model-usage`.
Proves: Unproven (unit tests `live.rs`: `cap_is_checked_before_each_entry`, `unknown_cost_stops_the_run`, `mock_cap_counts_tokens`)
Status: met

**HH-R147** WHEN an entry has run THE SYSTEM SHALL write `<out>/recorded/<switch>.json`: the
entry's model replies in order (assistant text, and tool calls with name and arguments), from the
thread it already reads (`view=all`), with every occurrence of the runner's API key and the
node's admin key replaced by `[redacted]`, and the number of replaced occurrences in that
entry's `redactions`.
Proves: Unproven (unit test `live.rs`: `recording_keeps_replies_in_order_and_redacts_the_keys`)
Status: met

**HH-R148** WHEN the run stops or ends THE SYSTEM SHALL write `<out>/live-results.json`
(`schema: 1`, `version` from `--live-version` else `unknown`, `model`, `advisorModel`,
`provider`, `mock`, `maxUsd`, `spendMicro`, `stoppedAt` or null, `entries: [{switch, scenario,
result, reason, tokens, costMicro, runIds, redactions}]`) and `<out>/live-report.md` with three
lists: Ready (result `pass`), Experimental (`fail` or `error`) and Not run (`not_run` or
`skipped`), written to paste into release notes; it SHALL exit 0 when no stop happened, whatever
the entries' results.
Proves: Unproven (unit tests `live.rs`: `report_has_every_entry_and_three_lists`, `failing_entries_still_exit_0`)
Status: met

### The script

**HH-R149** WHEN `scripts/live-check.sh --kit DIR --model ID` runs THE SYSTEM SHALL first run
`DIR/vam node check --json` and, unless it exits 0, print the rows that are not working and exit 2
without starting `vam-e2e`; a `DIR` without `vamd` and `vam` is refused the same way.
Proves: Unproven (script test `scripts/release/test/live-check.test.sh`, sections "node check fails, nothing starts" and "kit without vamd")
Status: met

**HH-R150** WHEN the node check passes THE SYSTEM SHALL run `vam-e2e run --firecracker --live
--real --model ID --max-usd <--cap-usd, default 1> --live-version <DIR/vam --version>` with
`VAM_E2E_VAMD=DIR/vamd`, `VAM_E2E_SKIP_BUILD=1`, and the Firecracker, jailer, kernel and rootfs
paths from `/var/lib/vam/assets` (the files `vam node init` installed from the kit) unless the
caller's environment sets them, passing `--only`, `--provider`, `--advisor-model`, `--state-dir`
and `--out` through, and exit with its exit code unless HH-R151 fails.
Proves: Unproven (script test, section "the runner gets the kit's vamd and the node's assets", with a stub `vam-e2e` that prints its arguments and environment)
Status: met

**HH-R151** WHEN the runner has finished THE SYSTEM SHALL scan the whole `--out` directory with
gitleaks and the repo's `.gitleaks.toml` (command from `GITLEAKS`, default `gitleaks`, as
`scan.sh` check 5), the minted-key pattern of `scan.sh` check 3 (`vam_sk_(dev_)?` and 64 hex),
and two added patterns: the runner's own key form (`vam_sk_e2e_` and 64 hex) and the provider key
patterns of `bench.yml` (`sk-` or `vck_` followed by 10 key characters); on any finding, or when gitleaks is missing, it SHALL copy nothing into the
repository, name each finding's file (never its value) and exit 1.
Proves: Unproven (script test, sections "a planted key is refused" and "no gitleaks, nothing copied")
Status: met

**HH-R152** WHEN the scan is clean and the report is from a real model (`mock: false`) and not
stopped THE SYSTEM SHALL copy it to `bench/live/<version>.json` and `bench/live/<version>.md`
and the recordings to `bench/live/<version>/recorded/`, when the checkout is writable, else print
those paths; a mock or stopped report is never copied.
Proves: Unproven (script test, sections "a real report is copied" and "a mock report is not copied")
Status: met

**HH-R153** WHEN an entry fails live THE SYSTEM SHALL change nothing else: no code reads
`bench/live`, no default or profile changes, and the release can go ahead (design answer 3).
Proves: Unproven (review: no Rust or script outside `live-check.sh` and `vam-e2e` reads `bench/live`, checked by `grep -rn "bench/live" crates scripts` in the wave review)
Status: met

**HH-R154** WHEN the phase ships THE SYSTEM SHALL document in `e2e/README.md` a "Live check"
section: the Mac Lima runbook (install the kit with `vam node init`, node check, the script, the
key prompts as in the bench runbook), the cap and its one-entry overshoot, what ready means, and
how a developer turns a recording into content-matched `mock` rules by hand for a scenario that
passed on the mock and failed live.
Proves: Unproven (docs; `vam-e2e check --docs` stays clean)
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-16 | design 2.3 | A | coordinator for Roshan | | The cap reads each run's own receipt and events (bench cost rule), not `GET /v1/node/model-usage`, which needs `brokers:admin` (CodeRabbit note). |
| 2026-12-16 | design 2.4, data row 3 | B | coordinator for Roshan (keeps design/scenarios.md section 15) | | Recordings are reference files in `bench/live/<version>/recorded/`, not scenario mocks (keeps design/scenarios.md section 15). Question 1. |
| 2026-12-16 | design 2.3, section 4 | A | coordinator for Roshan | | The cap is enforced in `vam-e2e` (as bench `--max-usd`), not in the script; the script passes `--cap-usd` through. Flags added beyond the design: `--advisor-model`, `--provider`, `--state-dir`, `--out` (script), `--live-version`; result `skipped`; `live-report.md`; exit 3 on a stop. |
| 2026-12-16 | design section 5 | A | coordinator for Roshan | | Secret scan is gitleaks plus key patterns, not the refused-names list (that list is file names only; CodeRabbit note). |
| 2026-12-16 | design section 4, release row | A | coordinator for Roshan | | The release step lives in the `/release` skill, outside the repo: offered as a skill edit card at phase close, not a requirement here. |
| 2026-12-16 | HH-R149 to R152 | A | orchestrator | wave PR | The script test lives at `scripts/release/test/live-check.test.sh`, so the existing CI step (`scripts/release/test/run.sh`) runs it; `VAM_LIVE_DEST` is a test seam for the copy target. |
| 2026-12-16 | HH-R144 | A | orchestrator | wave PR | `set-node` model ids also take `{{model}}` (the pinned model) and `{{advisorModel}}`, so the advisor scenario allows the real models on a live run. |
| 2026-12-16 | judge entry | A | orchestrator | wave PR | The judge scenario asks for a two-item plan: the judge only checks a task with a plan of two or more items (JA-R23). |
| 2026-12-16 | design 2.2 | A | coordinator for Roshan | | Two entries added (repair-budget, thinking-keep) so the HH9 grid candidates can become ready; switch names match HH9. |
