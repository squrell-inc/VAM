# Workstream: Gap notes and the capability map

```yaml
status: active
slug: gap-notes
current_phase: GN1
design_docs:
  - design/gap-notes.md
specs:
  - spec/features/gap-notes/1-host-gap-notes.md
```

## Goal

vamd records what held each run back as host-written gap notes, admins read them grouped
(route approved by Roshan 10 Dec 2026), later the Squrell App shows them, the agent gets a capability map
frozen per run, can add its own note, and can ask for any public site for one task.

## Out of scope

See design/gap-notes.md section 8 and each phase spec's "Out of scope".

## Locked decisions

1. Harness decisions 6 and 9; notes are host truth, never memory (N0, N5).
2. No model, tool or guest text in host-written notes.
3. No AI trailers in commits or PR bodies (AGENTS.md).

## Phases

| Phase | Name | Done |
|---|---|---|
| GN1 | Host gap notes | 2026-12-10 (#415, #418) |

### Phase GN1 — Host gap notes

**Goal:** gap notes written from host records at run end; admin route and CLI (route approved by Roshan 10 Dec 2026).
**Depends on:** main
**Plan:** approved 2026-12-10 (coordinator, harness delegation)
**Exit:** GN-R1..R10 met with unit tests; GN-R11..R15 (or R16) met; 7 scenarios active and green.

**Scenario delta**

| Scenario | Change | Layer | Given | Proves |
|---|---|---|---|---|
| `a-denied-site-becomes-a-gap-note` | new | process | org-admin, agent-with-shell-and-no-internet | R1-R4, R11, R15 |
| `a-loop-stop-becomes-gap-notes` | new | process | as `repeated-identical-call-is-caught-and-observed` | R2, R5-R7 |
| `a-spent-repair-budget-becomes-a-gap-note` | new | process | as `invalid-call-is-resampled-once-before-a-typed-error` | R6 |
| `a-run-that-ran-clean-writes-no-gap-note` | new | process | org-admin, agent-plain | R9 |
| `gap-notes-group-across-runs-and-respect-the-range` | new | process | org-admin, agent-with-shell-and-no-internet | R3, R11, R12 |
| `gap-notes-name-no-people-and-only-admins-read-them` | new | process | org-admin, org-member | R1, R13, R14 |
| `erasing-a-space-erases-its-gap-notes` | new | process | as `deleting-a-space-erases-it-at-once` + egress probe | R10 |

All seven read notes through the route (or `--local` if Roshan declines it), so they stay
`pending` until W2.

**Items**

- [x] `GN-1.1` table `gap_notes` + schema init (R1); new module `crates/vam-orchestrator/src/gap_notes.rs`.
- [x] `GN-1.2` writer: called once after a run's terminal commit (`catalog.rs` `complete_run_with_result_now`, and every other terminal path that commits a run end), best effort, logs on failure (R2, R8).
- [x] `GN-1.3` mapping: denials with a fix or QUOTA from `policy.decided` and the run copies of `egress.decided`; hits; first fix wins (R3, R4); loop warnings counted from the thread log by `LOOP_OBSERVATION_PREFIX` (R5); run error prefixes, tool by advertised-name match (R6); no copied text (R7); cap 64 (R9).
- [x] `GN-1.4` Space erase deletes notes in `erase_space_rows` (R10); 90-day sweep at vamd start and in an existing periodic sweep (R10).
- [x] `GN-1.5` unit tests: `writer_failure_leaves_the_run_unchanged`, `writer_caps_notes_per_run`, `sweep_drops_notes_older_than_90_days`, mapping tests per kind.
- [x] `GN-1.6` (after Roshan's yes) proto `GetNodeGapNotesResponse`, openapi entry, route `GET /v1/node/gap-notes` (`users:admin`), CLI `vam node gap-notes` (R11-R15); scenarios active. If he declines: `--local` CLI (R16) and scenarios read with it (a scenario `then` change, class B, to the coordinator/Roshan).

**Waves** (folded to save CI)

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| 0+1 | 7 pending scenarios + GN-1.1..1.5 | R1-R10 by unit tests (scenarios stay pending) | vam | Sonnet medium | 90 min | — | [x] | claude/gn1-host-notes |
| 2 | GN-1.6 | R11-R15 and all 7 scenarios | vam | Sonnet medium | 60 min | 0+1, Roshan's route answer | [x] merged cb95373 | #418 |

CI line, wave 0+1: `CI: none active (7 scenarios pending until W2)`.
CI line, wave 2: `CI: scenarios=a-denied-site-becomes-a-gap-note,a-loop-stop-becomes-gap-notes,a-spent-repair-budget-becomes-a-gap-note,a-run-that-ran-clean-writes-no-gap-note,gap-notes-group-across-runs-and-respect-the-range,gap-notes-name-no-people-and-only-admins-read-them,erasing-a-space-erases-its-gap-notes`.

**Open questions** (each with a default)

- Where the writer hooks when a run ends through a path other than `complete_run_with_result_now` (stop, timeout, session end): default, one helper called from each terminal commit; W1 plan lists them.
- Thread log read at run end: default, read the run's main lane once via `vam_storage::thread_log`, the same reader `api/threads.rs` uses; skip loop warnings (log only) if the log is unreadable.
