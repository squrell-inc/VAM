---
feature: bench-baseline
code: BB (BB1 used BB-R1 to BB-R16; BB2 used BB-R20 to BB-R39; BB3 uses BB-R40 to BB-R54)
lane: feat/bench-baseline
phase: BB3
title: Run inputs and card
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (thread "Spec the benchmark's next phase (BB3)", 2026-12-19 06:35Z: "I approve your BB3 spec", questions 1 to 3 as recommended)
approved_at: 2026-12-19
verified_at: 2026-12-19 (lane commit adf32be, no wave PR at Roshan's word; local: vam-e2e tests 264+ pass, clippy 1.97.0, script tests 17 + 10 + CI tier 91, actionlint; mock bench.yml run 50456043096 slices=bfcl cases=3 green with one BENCH-META line and 3 case lines, bench-card --allow-mock on its log exits 0)
design: design/bench-baseline-part-1.md (sections 5 "Card" and "Findings note", 6 "bench.yml inputs", 7, 8, 9, 11, 13 row BB3)
scope: https://claude.ai/artifact/L8wUxiWnahfjrBRXA5ajd1 (Part 1)
design_page: https://claude.ai/artifact/WGG6AN7QJqNVmS3j2dJBDQ
tracker: this file
depends_on: BB2 (spec/features/bench-baseline/2-bfcl-bridge-and-runner.md, verified; VAM PR 498, 9f65c25)
new_routes: []
changed_routes: []
new_protocol: []
new_build_options: []
new_dependencies: []
locked_decisions_relied_on:
  - Slice runs print case lines between BENCH-CASES-JSONL-BEGIN/END and rows between BENCH-RESULTS-JSON-BEGIN/END in the job log; threads read logs, not artifacts (BB-R38).
  - Slice results are never merged into bench/results (BB-R36); the card is their only record.
  - The runner's `--cases all|N` already exists (BB-R29); `--max-usd` stops starting new cases past the cap (exit 3).
  - bench.yml stays dispatch-only; the key grep runs on everything a job prints or uploads.
  - The standing owner thread runs every paid round, within the cap Roshan set, and only on his word for Check 1 (design §7, §9).
  - Requirement ids never appear in scenario files or tests' names.
  - VAM commits carry no AI attribution (AGENTS.md), only Roshan's Signed-off-by.
---

# BB3: Run inputs and card

## Intent

Let the owner thread start a slice run on the first N cases from `bench.yml`, and turn the job logs
of one round into a dated, read-only card (Markdown + rows JSON + case lines) with one command, plus
a findings note template. After BB3, Check 1 (probe, Lite, Beast) can run from the owner thread on
Roshan's word, with no more code.

## Out of scope

- Running Check 1 or any paid run. BB3 is proved by tests, a free mock dispatch and a card made from
  that mock log (marked mock, never committed).
- Writing a findings note's content (the owner thread does that per round); BB3 only adds the template.
- Filling the findings note from the card automatically (Later, tracked).
- τ² (Part 2), the VAM-only slice and wider card fields (Part 3).
- Any VAM route, proto field, prompt, tool, profile or release build change, and any change to the
  runner's `run` command (the meta line is printed by bench.yml's shell, not the runner).
- Changes to `bench/results/`, or to `bench-merge` other than its BB-R36 message text (BB-R50).

## Requirements

### bench.yml inputs

**BB-R40** WHEN `bench.yml` is dispatched with the new input `cases` (default `all`) and `slices: bfcl`
THE SYSTEM SHALL pass `--cases <value>` to the slice run (the runner's own `--cases`, BB-R29; with
`mock=true` that is the first N scripted cases, BB-R37). The input check moves from inline YAML into
`scripts/ci/check-bench-inputs.sh`, called by the bench job's "Check inputs" step: a `cases` value that
is not `all` or a whole number from 1 to 200 SHALL fail that step with one `::error::` line before the
node starts; WHEN `slices` is empty and `cases` is not `all` it SHALL fail the same way (`cases needs
slices`); WHEN `slices` is empty and `cases` is `all` the job SHALL run exactly as today.
Proves: (script test: `scripts/ci/test-bench-inputs.sh` calls `check-bench-inputs.sh` with `all`, `3`,
`200`, `0`, `201`, `x`, and `3` with empty slices; CI: a mock dispatch with `slices=bfcl cases=3` is
green and its log shows 3 case lines; `actionlint` clean in `checks` as today)
Status: met

**BB-R41** WHEN a slice job prints its results THE SYSTEM SHALL print from the bench job's shell step,
before `BENCH-CASES-JSONL-BEGIN`, exactly one line `BENCH-META <json>` holding `sha` (`git rev-parse
HEAD`), `ref`, `runId` and `runAttempt` (from the `github` context), `jobUrl` (the run's URL plus the
job id looked up once through the Actions API with the job's own token, or the run URL when that
lookup fails), `model` (the dispatched model, `mock` when mock), `profile`, `maxUsd`, `cases` (as
asked), `mock` (bool), `sliceVersion` and `bfclVersion` (read from `e2e/public/bfcl-slice.yaml`), and
`startedAt`/`endedAt` (`date -u`, ISO 8601); the line SHALL pass the key grep like the rest.
Proves: (script test: `scripts/ci/test-bench-inputs.sh` also runs the meta builder
`scripts/ci/bench-meta.sh` with fixed inputs and checks every field; CI: the BB-R40 mock dispatch log
holds exactly one `BENCH-META` line that parses as JSON)
Status: met

### The card writer (`vam-e2e bench-card`)

**BB-R42** WHEN `vam-e2e bench-card --name <name> --log <file> [--log <file> ...] --out <dir>` runs
THE SYSTEM SHALL read each GitHub job log (with or without GitHub's leading timestamps), take its
`BENCH-META` line, the lines between `BENCH-CASES-JSONL-BEGIN`/`-END` and the JSON between
`BENCH-RESULTS-JSON-BEGIN`/`-END`, and write `<dir>/<name>.md`, `<dir>/<name>.json` and
`<dir>/<name>-cases.jsonl`; `<name>` SHALL match `YYYY-MM-DD-<label>` (lowercase letters, digits and
dashes in the label). It exits 0 on success.
Proves: (Rust unit tests: `bench_card.rs` `reads_logs_with_and_without_timestamps`,
`name_must_be_dated`)
Status: met

**BB-R43** WHEN the card writer finds any of these THE SYSTEM SHALL write nothing and exit 2 with one
line naming the log and the reason: no `BENCH-META` line; no case lines at all (a job cut before it
printed them); a case line or rows JSON that does not parse; two logs with the same model; logs whose
`sha` or `sliceVersion` differ; a string matching the bench.yml key pattern
`\bsk-[A-Za-z0-9_-]{10,}|vck_[A-Za-z0-9_-]{10,}` anywhere it would write; or any of the three output
files already existing (`card exists, cards are never edited`). The pattern SHALL live in one file,
`scripts/ci/key-pattern.txt`, read by bench.yml, the card writer (at build time) and BB-R49's check.
Proves: (Rust unit tests: `bench_card.rs` `refuses_no_meta`, `refuses_no_case_lines`,
`refuses_bad_json`, `refuses_same_model_twice`, `refuses_mixed_sha`, `refuses_mixed_slice_version`,
`refuses_key_shapes`, `never_overwrites`)
Status: met

**BB-R44** WHEN a log's meta says `mock: true`, or its model (meta, rows or case lines) is `mock` or
`mock-model`, THE SYSTEM SHALL refuse it with exit 2 unless `--allow-mock` is given; with
`--allow-mock` the card's title and first line SHALL say `MOCK - not a baseline`.
Proves: (Rust unit test: `bench_card.rs` `mock_needs_allow_mock`, on a fixture made from the BB2 mock
dispatch log; end to end: the wave runs `bench-card --allow-mock` on the BB-R40 mock dispatch log in a
temp dir and the command exits 0)
Status: met

**BB-R45** WHEN the card writer writes `<name>.json` THE SYSTEM SHALL write `{card, slice,
sliceVersion, bfclVersion, sha, jobs: [meta + that job's results JSON, one per log, in --log order]}`,
taking `sliceVersion` and `bfclVersion` from the meta lines; `<name>-cases.jsonl` SHALL hold every case
line of every log, grouped by log in --log order and in slice order within a log, unchanged; both SHALL
be byte-identical for the same inputs.
Proves: (Rust unit tests: `bench_card.rs` `json_shape`, `cases_kept_unchanged`, `same_input_same_bytes`)
Status: met

**BB-R46** WHEN the card writer writes `<name>.md` THE SYSTEM SHALL write, in this order: title and a
line `Read-only: written by vam-e2e bench-card, never edited`; a run table (per job: model, profile,
cases asked and run (`casesRun`), cap (`maxUsd`), spend (summed from the job's case lines' `usd`),
`stoppedAt`, job link) plus VAM `sha`, slice and bfcl-eval versions; a headline table per model from
its `category: all` row (`passRate` with `agentCases`, `benchFaults`, `infraFaults`, USD total from
case lines and `usdPerCase`, `tokensInPerCase`/`tokensCachedPerCase`/`tokensOutPerCase`); WHEN two or
more models ran, a shared-cases row per model computed from case lines over only the cases every
model ran; a category table per model (the results' rows); a tool-choice table per model
(`firstCallRight`, `wrongTool`, `noCall`, `irrelevantCall`, `timedOut`, `detourCases`,
`extraCalls`); and the ten most common `bfclError` values per model with counts, ties ordered by
name. Numbers SHALL come only from the logs; the file SHALL be byte-identical for the same inputs.
Proves: (Rust unit tests: `bench_card.rs` `md_sections_in_order`, `shared_cases_only_with_two_models`,
`headline_matches_rows`, `top_errors_counted_and_tie_broken`; a golden file test against a fixture pair
of logs)
Status: met

**BB-R47** WHEN any job of the card stopped early (`stoppedAt` is `cap` or `faults`, or its log has
case lines but no rows end marker because the job hit its time limit) THE SYSTEM SHALL mark that job
`partial` in the run table and put `Partial: <models> stopped early (<reason>)` under the title; for a
log with case lines but no rows JSON, the rows SHALL be rebuilt from its case lines with BB2's row code
(not a copy).
Proves: (Rust unit tests: `bench_card.rs` `partial_cap`, `partial_faults`, `cut_log_uses_case_lines`)
Status: met

### Card files in the repo

**BB-R48** WHEN BB3 lands THE SYSTEM SHALL hold `bench/baselines/README.md` (what a card is, its three
files, card naming `YYYY-MM-DD-rc<n>-<round>`, findings naming `bench/findings/YYYY-MM-DD-<round>.md`,
how to make one: dispatch commands for probe, Lite and Beast, fetching job logs with
`gh api repos/squrell-inc/VAM/actions/jobs/<id>/logs`, then `bench-card`) and
`bench/findings/TEMPLATE.md` with the five sections of design §9: Headline; Top patterns (max 5, each
with case count, one real example and where it lives: bench, tool, prompt, harness or model); Ranked
tweaks (expected fixed cases, confidence); Bench fixes; Spend (per model, ledger total vs cap).
Proves: (script: `scripts/ci/check-bench-cards.sh` finds both files and the template's five headings)
Status: met

**BB-R49** WHEN a PR or push changes files under `bench/baselines/` or `bench/findings/` THE SYSTEM
SHALL fail the `checks` job if an existing file other than `README.md` or `TEMPLATE.md` is changed,
renamed or deleted (compared with the PR's merge base, or with the push's `before` commit; the checks
step fetches enough history for that), if any job in a card `.json` has `mock: true`
(`jq '.jobs[].mock'`), if a new card lacks any of its three files, or if a key-pattern string
(BB-R43) is in any of them.
Proves: (script test: `scripts/ci/test-check-bench-cards.sh` builds a temp git repo and checks one
case per rule plus a clean add; CI: the check is green on the wave PR)
Status: met

**BB-R50** WHEN BB3 lands THE SYSTEM SHALL change BB-R36's `bench-merge` message to `bench-merge: slice
results are not merged into bench/results (make a card with vam-e2e bench-card)` and update
`e2e/README.md` "Bench on GitHub Actions" with the `slices` and `cases` inputs, both `stoppedAt`
spellings (`max-usd` for scenario runs, `cap` and `faults` for slice runs) and a pointer to
`bench/baselines/README.md`.
Proves: (Rust unit test: `bench.rs` `merge_refuses_slice_results` with the new text; review check on
the README diff)
Status: met

### Boundaries

**BB-R51** WHEN BB3 lands THE SYSTEM SHALL leave VAM routes, prompts, tools, profiles, release builds,
the bench bridge, the slice file and scenario runs without `--slice` unchanged, and SHALL add no
Python or Rust package.
Proves: (review check, by the spec reviewer: the wave PR's diff touches no file under `proto/`,
`crates/vam-orchestrator/src/`, `crates/vam-runtime/src/`, `crates/vam-spec/src/` or `e2e/public/`, and
adds no package to `Cargo.lock`; CI: a mock dispatch with `slices` empty on the wave branch stays green
with the 20 passing scenario trials of BB1's run 50366278191)
Status: met

## Notes for the build

- Files: `crates/vam-e2e/src/bench_card.rs` (+ subcommand in the CLI), fixtures under
  `crates/vam-e2e/tests/fixtures/bench-card/` (two short logs made from the BB2 mock run's log with the
  model renamed, one with GitHub timestamps), `scripts/ci/check-bench-cards.sh`,
  `scripts/ci/test-check-bench-cards.sh`, `scripts/ci/test-bench-inputs.sh`,
  `bench/baselines/README.md`, `bench/findings/TEMPLATE.md`, `.github/workflows/bench.yml`,
  `.github/workflows/rust.yml` (checks step).
- The rows rebuild for a cut log (BB-R47) should call BB2's existing row code, not copy it.
- One wave PR is enough (size S); fast CI tier, no `lane=yes`. The end-to-end proof is one free
  mock dispatch with `slices=bfcl cases=3` on the wave branch.
- After the phase is verified: the owner thread "Run and review the VAM baseline benchmark" runs
  Check 1 on Roshan's word (probe `cases=3` cap 0.10, Lite `cases=all` cap 1.00, Beast `cases=100`
  cap 5.00, models `anthropic/claude-haiku-5.5` then `anthropic/claude-opus-5.5`), makes the card
  `YYYY-MM-DD-rc9-check1` from the Lite and Beast logs and writes the findings note. BB2's finding
  (integers reach MCP servers as floats) goes into that note.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-19 | BB-R41 to BB-R47 | B | Roshan, with this spec (2026-12-19), question 1 | — | Design §5 says the owner thread writes the card; BB3 adds a `vam-e2e bench-card` command (with its refusals, never-overwrite rule and `--allow-mock`) and a `BENCH-META` log line, so card numbers never pass through hand copying. Test tool only, no VAM route. |
| 2026-12-19 | BB-R49 | B | Roshan, with this spec (2026-12-19), question 2 | — | Design §5 says cards and notes are never edited; BB3 enforces it with an add-only check in `checks`. |
| 2026-12-19 | BB-R44 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | lane commit adf32be | The mock end-to-end proof runs `bench-card --allow-mock` on the mock dispatch's log in a temp dir (exit 0) instead of attaching the card to a wave PR, since BB3 had no wave PR. |
| 2026-12-19 | BB-R46 | A | Roshan's standing wave approval (2026-12-02); no behaviour change | lane commit adf32be | The golden test compares the card's Markdown against `crates/vam-e2e/tests/fixtures/bench-card/2026-12-19-golden.md`, built from in-test log text rather than fixture log files. |
| 2026-12-19 | BB-R36 (BB2, verified) | A | Roshan, with this spec (2026-12-19) | — | BB-R50 changes the `bench-merge` refusal text from "(cards come in BB3)" to point at `bench-card`; same behaviour, BB2's test updated. |
