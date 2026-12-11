---
feature: triage
code: TR
lane: feat/triage
phase: TR3
title: Route in status and gap notes
status: shipped
shipped: 2026-12-11
approved_by: coordinator on Roshan's behalf under the harness drive, 2026-12-11 11:11Z
design: design/triage.md (sections 2, 3 row "Declines leave no trace", 5 "Status and gap notes (TR3)", 6, 7 row "Gap notes (GN1) not on main", 10 row TR3; question 6)
design_page: https://claude.ai/artifact/RFGcoZ1iu1p8o46TaiLyFF
tracker: .cursor/workstreams/triage.md
depends_on: TR1 (verified, 49e484f); GN1 on main (met); for TR-R30 only, GN2 on Squrell-App main
new_routes: []
changed_routes:
  - GET /v1/runs/{id}/status  # additive: `lines[]` may start with one fixed route line; no new field, schema unchanged (extends TB-R35)
  - GET /v1/node/gap-notes  # additive: `kind` enum gains `declined`; same row shape (as GN4 added `agent_note`)
new_protocol: []  # proto `GapNoteRow.kind` is a string; only its comment lists the new kind
locked_decisions_relied_on:
  - Harness decision 9, ledger and memory rule (N0): the route is a host fact; the `why` line is never stored in route facts, shown in status or put in a gap note (it stays only in the thread transcript).
  - Harness decision 6, the harness never loosens security (`.cursor/workstreams/harness.md:57`): a line and a note grant nothing.
  - Gap-notes locked decision 2, no model, tool or guest text in host-written notes (`.cursor/workstreams/gap-notes.md:26`); N5, gap notes never flow into memory.
  - Task board TB-R35 and TB-R37 (`spec/features/task-board/3-hand-offs-and-status.md:98, 106`): status lines are fixed templates over stored rows, one store read path, no model call.
  - Design section 5: no new API route, no wire change.
---

# TR3: Route in status and gap notes

Notes: read on `feat/triage` at `49e484f`. The status route is `crates/vam-orchestrator/src/run_status.rs`:
`read_facts` (`:289`) reads every fact under one store lock, `render` (`:147`) builds `lines[]`
(current step, then waits) and cuts it to `LINES_MAX` 10 (`:20`, `:155`). `run_routes` rows are read
by `run_facts.rs:804` `run_routes`, which takes the store lock itself and whose comment says it is
read for the receipt only (`:803`). The gap-note writer is `gap_notes.rs`: `map_run` (`:251`) builds
a run's notes, cut to 64 (`:278`), and `try_write_gap_notes` (`:295`) runs once at a terminal state.
Kinds are constants at `:28-31`. The CLI's fixed sentences are `crates/vam-cli/src/cmd/node.rs:536`
`gap_sentence`. The route documents the kind as an enum in `docs/api/openapi.yaml:8106`
(`[denial, loop_warning, loop_stop, repair_budget]`) and as a string comment in
`proto/vam/v1/orchestrator.proto:305-306`.

GN2 ("What would have helped", Squrell App) is built and verified, but only on Squrell-App
`feat/gap-notes` (#105, #106), not on its main. Its `gapSentence` (`src/services/gapNotes.ts`) shows an
unknown kind as "Agents were held back", so it needs a sentence for `declined` (TR-R30).

## Intent

When a run has picked a route, `GET /v1/runs/{id}/status` starts with one fixed line saying which
route it is on. When a run's last pick was `decline`, vamd writes a `declined` gap note with no
subject and no text, so admins see how often agents declined. The CLI and the app show it with a
fixed sentence. All text is vamd's own; no model text.

## Out of scope

- A route field in the status body, or the route in the Squrell App's run views (design section 10, later).
- Any change to `choose_route`, `run_routes`, the receipt or the lever (TR1).
- Benchmark tasks (TR2).
- A `declined` note carrying the request, the `why` or any reason text.
- The capability map and agent-written notes (GN3, GN4).

## Requirements

**TR-R25** WHEN `GET /v1/runs/{id}/status` is called for a run with at least one `run_routes` row
THE SYSTEM SHALL put one fixed line first in `lines[]` for the run's last route (highest `seq`),
then the TB-R35 lines, still at most 10 (the route line is never the one cut). The lines, kept in
`vam-spec` `triage.rs` beside `route_line`:
`do` "Chose to do it itself"; `make` "Chose to make something to look at"; `ask` "Chose to ask
first"; `hand` "Chose to hand it to another agent"; `unblock` "Chose to propose a change that
unblocks it"; `decline` "Chose to decline this request". The rows are read in the same store pass
as the other facts (TB-R37); no `why`, model text or new field. A run that has ended shows its line
too (TB-R36).
Proves: `the-status-route-starts-with-the-route-the-run-chose`, `a-run-that-declines-becomes-a-declined-gap-note`;
unit test `ended_run_status_keeps_the_route_line` (new);
unit tests `status_starts_with_the_last_route`, `route_line_is_kept_under_the_ten_line_cap`,
`every_route_has_a_status_line` (new)
Status: met

**TR-R26** WHEN a run has no `run_routes` row (lever off, or no pick) THE SYSTEM SHALL answer the
status route exactly as before TR3.
Proves: `where-are-you-is-answered-without-a-model-call` (unchanged, stays green); unit test
`status_has_no_route_line_without_a_pick` (new)
Status: met

**TR-R27** WHEN the gap-note writer runs for a terminal run (GN-R2) whose last `run_routes` row is
`decline` THE SYSTEM SHALL add one note with `kind` `declined`, `reason`, `subject` and
`fix_change` empty, and `hits` 1, inside the 64-note cap like any host note; and SHALL write no
`declined` note when the run has no row or its last route is not `decline`. It reads only the route
rows for this, never the `why`, the thread or the run's text.
Proves: `a-run-that-declines-becomes-a-declined-gap-note`, `the-status-route-starts-with-the-route-the-run-chose`
(decline then do: no note); unit tests `declined_note_only_when_the_last_route_is_decline`,
`declined_note_has_no_text` (new, `gap_notes/tests.rs`)
Status: met

**TR-R28** WHEN an admin calls `GET /v1/node/gap-notes` THE SYSTEM SHALL return `declined` notes as
ordinary rows grouped by kind, reason and subject (one row per range and agent filter, `runs` the
number of declining runs), with no other change to the body. `docs/api/openapi.yaml` adds
`declined` to `GapNoteRow.kind` and names it in the route description; the proto comment on
`GapNoteRow.kind` lists it. This is an additive contract change to a published enum, not a new route.
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: unit test `two_declining_runs_make_one_row_with_runs_2` (new); `a-run-that-declines-becomes-a-declined-gap-note`
Status: met

**TR-R29** WHEN `vam node gap-notes` prints a `declined` row THE SYSTEM SHALL use the fixed
sentence "declined requests" (then `runs=`, `agents=`, `last-seen=` as for every row).
Proves: `a-run-that-declines-becomes-a-declined-gap-note` (cli step); unit test
`gap_sentence_for_declined` (new, `node.rs`)
Status: met

**TR-R30** WHEN the Squrell App's "What would have helped" tab shows a `declined` row THE SYSTEM
SHALL show the fixed sentence "Agents declined N requests" ("1 request" for one), N the row's
`runs`, instead of the "Agents were held back" fallback. Built on a Squrell-App `feat/triage` branch
cut from its main once GN2 is there; until then this requirement waits and the VAM half ships alone.
Proves: Squrell-App unit test in `src/services/gapNotes.test.ts` (new case, vitest)
Status: met (Squrell-App PR #108, released alongside this lane)

**TR-R31** WHEN TR3 ships THE SYSTEM SHALL describe the route line in the `lines[]` row of
`docs/src/content/docs/orchestrator/session.md` ("Where is a run?") and in the status route's
`lines` description in `docs/api/openapi.yaml`, and note the status line and the `declined` note in
the `choose_route` section of `docs/src/content/docs/runtime/tools.md`.
Unproven: docs; checked by `vam-e2e check` and the spec review.
Status: met

## Scenarios (proposed, `e2e/scenarios/`, all `needs: process`, mock model)

| Scenario | Shape |
|---|---|
| `the-status-route-starts-with-the-route-the-run-chose` | `agent-plain`, `harness: {loop: {triage: true}}`: picks `decline`, then `do`, then finishes. Status `lines.0` is "Chose to do it itself"; gap notes for this agent show `totals.notes` "0" |
| `a-run-that-declines-becomes-a-declined-gap-note` | `agent-plain`, lever on: picks `decline` with why `why-marker-8`, finishes with `task_complete`. Status `lines.0` is "Chose to decline this request"; admin reads `/v1/node/gap-notes?agent=` with `rows.0.kind` `declined`, `reason` "", `subject` "", `runs` "1", and the body lacks `why-marker-8`; `vam node gap-notes` prints "declined requests" |

## Notes for the build

- `run_routes` takes the store lock, and `read_facts` already holds it (a std `Mutex`, not
  re-entrant): read the last route inside `read_facts`'s locked block, or add a helper that takes a
  `&Connection`. Update the "read for the receipt only" comment at `run_facts.rs:803`.
- The writer gets the last route through `RunRecords`, so `map_run` stays pure and testable.
- VAM `feat/gap-notes` (not yet on main) adds `agent_note` to the same enum and `source`/`text`
  columns (GN4, GN-R49). If it lands first, merge main, add `declined` after `agent_note`, write the
  note with `source` `host`, and count it in the host-note cap.
- The design's status example is "Chose to make something to look at"; the other five lines follow it.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-11 | TR-R30 | A | coordinator | spec | Design says VAM only; GN2 (app tab) is built on Squrell-App feat/gap-notes, so the `declined` sentence is one small app change that waits for GN2 on Squrell-App main. The VAM half ships alone. |
| 2026-12-11 | TR-R25 | A | coordinator | spec | Extends TB-R35: the status `lines[]` may start with one fixed route line; no new field. |
| 2026-12-11 | scenario id | A | build session | TR3 PR | The proposed id `a-declined-request-becomes-a-declined-gap-note` is renamed `a-run-that-declines-becomes-a-declined-gap-note`. Scenarios run in id order on one shared node, and the old id sorted before `a-denied-site-becomes-a-gap-note`, whose unfiltered read (`totals.runs: "1"`) then also counted the declined note and failed. The new id sorts after it. No requirement or `then` changes. |
