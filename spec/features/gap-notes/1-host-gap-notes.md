---
feature: gap-notes
code: GN
lane: feat/gap-notes
phase: GN1
title: Host gap notes
status: shipped
shipped: 2026-12-10
verified_at: 2026-12-10  # W0+1 VAM #415, W2 VAM #418; 7 scenarios active and green locally, CI green; spec review passed (R2 gap fixed in #415)
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z); route GN-R11..R15 approved by Roshan 2026-12-10
approved_at: 2026-12-10
design: design/gap-notes.md (sections 2, 3, 4 "Route (GN1)", 5, 6, 8 row GN1, 9)
tracker: .cursor/workstreams/gap-notes.md (made at /build)
new_routes:
  - GET /v1/node/gap-notes  # approved by Roshan 2026-12-10 14:15Z (decision card, design question 1)
changed_routes: []
locked_decisions_relied_on:
  - Harness decision 6, the harness never loosens security: notes grant nothing and change no Cedar rule.
  - Harness decision 9, ledger and memory rule (N0): gap notes are host truth in vamd, never memory; nothing here writes to vam.memory.
  - Typed denials (self-aware): the denial a refusal carries is built from host facts only; its subject is already cleaned (denials.rs). GN1 reads denials, it does not change them.
  - Guest-written text is never copied into a host record (call_check.rs prefixes are counted, not stored).
  - N5: gap notes never flow into memory; lessons only through the memory review run (M14).
  - N9: erase reaches gap notes (Space erase now; GN1 rows hold no person data, so the M12 person-erase hook has nothing to remove).
---

# GN1: Host gap notes

Notes: line numbers are VAM `main` at `b38f34d`.

## Intent

When a run is held back, vamd writes a gap note from its own records: a refused tool, site,
secret, connector or agent that someone could fix, a quota, a loop warning, a loop stop or a
spent repair budget. Admins read the notes grouped and counted, so the team sees what agents
were missing. No model, guest or prompt change.

## Out of scope

- The Squrell-App "What would have helped" tab (GN2).
- The capability map and its lever (GN3); the `note_gap` tool and any agent-written text (GN4).
- `propose_change` for undeclared public hosts (GN5).
- Notes from a judge or reviewer (lane 10), failed file parses (guest-side, no host signal), or
  plan steps (task board, lane 3).
- Any receipt, event, proto change outside the route's own response message, or memory write.
- Writing notes for runs that ended before GN1 shipped (no back-fill).

## Requirements

**GN-R1** WHEN vamd starts THE SYSTEM SHALL create the `gap_notes` table if missing, with the
columns of design section 3 (`id`, `run_id`, `space_id`, `agent_urn`, `agent_version`, `kind`,
`reason`, `subject`, `fix_change`, `hits`, `created_at`), `UNIQUE(run_id, kind, reason, subject)`
and an index on `created_at`, and no column that holds a user id, email or display name.
Proves: a-denied-site-becomes-a-gap-note; gap-notes-name-no-people-and-only-admins-read-them
Status: met

**GN-R2** WHEN a run reaches a terminal state (`receipt::TERMINAL_STATES`, so a stop or timeout
counts) THE SYSTEM SHALL run the gap-note writer once for that run, after the terminal state is
committed, reading only that run's host records: its `vam.v1.policy.decided` events, the
run's own copies of `vam.v1.egress.decided` (`events.rs` writes one under the run id), its run
error, and its thread log.
Proves: a-denied-site-becomes-a-gap-note; a-loop-stop-becomes-gap-notes
Status: met

**GN-R3** WHEN the writer finds a decided event that carries a typed denial with a `fix`, or a
denial with reason `QUOTA`, THE SYSTEM SHALL write one note with `kind` `denial`, `reason` the
`DenialReason` name, `subject` the denial's subject, `fix_change` the fix's `FixChange` name (or
empty), and `hits` the number of such events in the run with the same reason and subject; when those
events carry different fixes, `fix_change` is the first event's.
Proves: a-denied-site-becomes-a-gap-note; gap-notes-group-across-runs-and-respect-the-range
Status: met

**GN-R4** WHEN a denial has no `fix` and its reason is not `QUOTA` (a platform floor, an
owner's explicit deny, a publisher's rule) THE SYSTEM SHALL write no note for it.
Proves: a-denied-site-becomes-a-gap-note (the metadata address in the same run writes no note)
Status: met

**GN-R5** WHEN the run's thread log has user messages that start with `LOOP_OBSERVATION_PREFIX`
THE SYSTEM SHALL write one note with `kind` `loop_warning`, empty `reason` and `subject`, and
`hits` their count.
Proves: a-loop-stop-becomes-gap-notes
Status: met

**GN-R6** WHEN the run error starts with `LOOP_STOP_PREFIX` or `REPAIR_BUDGET_PREFIX` THE SYSTEM
SHALL write one note with `kind` `loop_stop` or `repair_budget`, `hits` 1, and `subject` the tool
name found by matching the error text against the run's advertised tool names: the one tool when
exactly one advertised name appears, else empty (an A-B alternation names two, so it is empty).
Proves: a-loop-stop-becomes-gap-notes; a-spent-repair-budget-becomes-a-gap-note (subject checked in both)
Status: met

**GN-R7** WHEN the writer builds a note THE SYSTEM SHALL copy no model, tool or guest text into
it: `subject` comes only from the denial's subject or the run's advertised tool names, and loop
kinds store counts only.
Proves: a-loop-stop-becomes-gap-notes (body lacks the observation text)
Status: met

**GN-R8** WHEN the writer fails (storage error, lock) or vamd stops before it runs THE SYSTEM
SHALL leave the run's terminal state, result and events unchanged, log the failure, and not retry.
Unproven: needs a fault injected between commit and write; proved by a unit test in the writer
module (`writer_failure_leaves_the_run_unchanged`).
Status: met

**GN-R9** WHEN a run ends with nothing held back THE SYSTEM SHALL write no note; and WHEN one
run would produce more than 64 notes THE SYSTEM SHALL keep the first 64 by event order (the design's limit, as
`MAX_DENIAL_ROWS_PER_SESSION`).
Proves: a-run-that-ran-clean-writes-no-gap-note. The cap: unit test `writer_caps_notes_per_run`.
Status: met

**GN-R10** WHEN a Space is erased (`erase_space_rows`) THE SYSTEM SHALL delete the gap notes whose
`space_id` is that Space in the same transaction; and WHEN a note is older than 90 days THE
SYSTEM SHALL delete it in vamd's periodic sweep.
Proves: erasing-a-space-erases-its-gap-notes. The sweep: unit test `sweep_drops_notes_older_than_90_days`.
Status: met

**GN-R11** (route, approved by Roshan) WHEN an org admin (`users:admin`, the scope of the
Org settings routes) calls `GET /v1/node/gap-notes` with optional `from`, `to` (UTC dates) and
`agent` THE SYSTEM SHALL return `vam.v1.GetNodeGapNotesResponse`: rows grouped by `kind`,
`reason`, `subject` with `fixChange`, `runs` (distinct runs), `hits` (sum), `agents` (distinct
agents), `agentUrns` (at most 5), `lastSeen` (RFC 3339), sorted by `runs` then `lastSeen`
descending, at most 200 rows, plus `totals.runs` (distinct runs with a note in the range) and
`totals.notes` (note rows in the range).
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: a-denied-site-becomes-a-gap-note; gap-notes-group-across-runs-and-respect-the-range
Status: met

**GN-R12** (route) WHEN `from` or `to` is missing THE SYSTEM SHALL default `to` to today (UTC)
and `from` to 29 days before `to`, both days inclusive (a 30-day window, as model-usage); and WHEN a date does not parse, `from` is after `to`, or the
range is longer than 92 days THE SYSTEM SHALL answer 400 `invalid_range` and read nothing.
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: gap-notes-group-across-runs-and-respect-the-range
Status: met

**GN-R13** (route) WHEN the caller lacks `users:admin` THE SYSTEM SHALL answer 403 with no rows;
and WHEN the caller is unauthenticated, 401.
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: gap-notes-name-no-people-and-only-admins-read-them
Status: met

**GN-R14** (route) WHEN the route answers THE SYSTEM SHALL include no user id, email or display
name in the body.
Contract: docs/api/openapi.yaml `/v1/node/gap-notes` get
Proves: gap-notes-name-no-people-and-only-admins-read-them
Status: met

**GN-R15** (route) WHEN an admin runs `vam node gap-notes [--from] [--to] [--agent] [--json]`
THE SYSTEM SHALL call the route and print one line per row (a fixed sentence per kind, the
subject, runs, agents, last seen) and a total line, or the body as JSON with `--json`.
Proves: a-denied-site-becomes-a-gap-note
Status: met

**GN-R16** (withdrawn 2026-12-10: Roshan approved the route, so the no-route fallback is not built) WHEN an operator runs `vam node gap-notes --local
[--state-dir]` on the vamd host THE SYSTEM SHALL open the node store read-only and print the same
grouping as GN-R15, refusing with a clear error when the store is not readable.
Proves: a-denied-site-becomes-a-gap-note (CLI step switched to `--local`)
Status: withdrawn

## Scenarios (new, `e2e/scenarios/`, all `needs: process`)

| Scenario | Shape |
|---|---|
| `a-denied-site-becomes-a-gap-note` | Like `egress-refuses-an-ungranted-host`: two refused hosts; route shows one `denial` `EGRESS_RULE` row for `example.com` with `fixChange` `ALLOW_HOST`, `runs` 1; no row for the metadata address; CLI prints it |
| `a-loop-stop-becomes-gap-notes` | Like `repeated-identical-call-is-caught-and-observed`: rows `loop_warning` (hits 1) and `loop_stop` (subject `read_file`); body lacks "you repeated" |
| `a-spent-repair-budget-becomes-a-gap-note` | Repeated invalid call with `calls.repairBudget` 1: row `repair_budget`, subject the tool |
| `a-run-that-ran-clean-writes-no-gap-note` | Plain chat; route `totals.notes` 0 |
| `gap-notes-group-across-runs-and-respect-the-range` | Two runs refused the same host: one row, `runs` 2, `hits` 2 or more; a call with no dates answers 200 with `from` 29 days before `to`; `from` after `to` and a 100-day range give 400 `invalid_range` |
| `gap-notes-name-no-people-and-only-admins-read-them` | Member gets 403; admin body lacks the member's id and email |
| `erasing-a-space-erases-its-gap-notes` | App run in a Space hits a refused host; Space erased; route shows no row |

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | GN-R3, R4 | A | coordinator 2026-12-10 | spec | Design said "each denial"; the spec keeps only denials with a fix, plus quota, so platform floors (the metadata address) and owner or publisher denies are not counted as gaps. Design section 2 updated to match. |
| 2026-12-10 | GN-R11, R13 | A | coordinator 2026-12-10 | spec | Design said "scope as model-usage" (`brokers:admin`, operator only); the spec uses `users:admin`, the Org settings scope, so GN2's Org settings tab can read it. |
| 2026-12-10 | GN-R11..R16 | B | Roshan 2026-12-10 14:15Z (decision card) | spec | Route `GET /v1/node/gap-notes` approved; GN-R16 (local CLI fallback) withdrawn. |
| 2026-12-10 | GN-R9, R10, R12 (scenarios) | B | coordinator 2026-12-10 14:54Z (harness drive; card to Roshan closed with option 1) | #418 | Three scenarios read the route with `?agent=` set to their own world agent, because CI runs all scenarios on one node and node-wide totals saw other scenarios' notes; the erase scenario's refusal now comes from an agent with no internet (a denial with a fix) in a new world piece `shared-app-shell-no-internet`, since an App-limit deny carries no fix. No product behaviour changed. |
