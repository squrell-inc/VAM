---
feature: ledger views
code: LV
lane: ledger-views (branch feat/ledger-views)
phase: LV2
title: Host plan note
status: shipped
shipped: 2026-12-12
approved_by: coordinator for Roshan (harness drive, standing approval 2026-12-10 03:53Z), 2026-12-11
design: design/ledger-views.md (sections 2 LV2 and its sequence diagram, 4 switches, 5 second bullet, 6 renderer rule, 7 row 2, 9 row LV2)
tracker: project files resourceful-harness/pages/design-ledger-views.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Harness decision 9, ledger and memory rule (N0): the ledger is pushed to the model; memory is not.
  - N6 renderer rule (Roshan, 2026-12-09): host-rendered context never calls memory recall itself.
  - H2 (Roshan, 2026-12-09): host-rendered context, behind a switch. This phase needs no guest or proto change.
  - Harness decisions 1 and 3: every lever is a named switch recorded on the run; it becomes a default only with a benchmark row.
  - A2 (Roshan, 2026-12-09): App keys cannot send raw harness switches; raw harness stays for the bench.
  - Harness-basics HB-R18: a note-lane recitation note is not stored and sits after the moving cache mark.
---

# LV2: Host plan note

Notes: line numbers are VAM `main` at `19c65f67`. "The broker" is `crates/vam-inference/src/broker.rs`
`process_request`; "the observer" is the thread recorder (`thread_recorder.rs`).

## Intent

With the switch `context.ledgerNote` on, vamd itself writes the plan note the model sees: on each main
request of a run whose thread has a board, the broker adds one note built from the thread's plan rows
and the run's waiting background jobs, after the observer has recorded the request, so it is never stored.
The guest's own todo recitation is turned off for that run, so there is only one note.

## Out of scope

- Turning the switch on by default (needs a paid benchmark row on Roshan's Mac, tracked).
- An App switch, SDK field or UI for it.
- Any guest (`vam-runtime`) or proto change.
- Memory facts, the pinned brief, gap-note text, tool results or message text in the note.
- Job mode (LV3).

## Requirements

**LV-R12** WHEN a run's harness is resolved THE SYSTEM SHALL offer a boolean switch
`context.ledgerNote`, default off, left out of the stored record while off (like `capabilityMap`),
settable only through the raw harness input that the bench uses (App keys refused as today, A2).
Proves: Unproven (unit test: vam-spec::harness::ledger_note_is_off_and_left_out_by_default)
Status: met

**LV-R13** WHEN a run's stored harness has `context.ledgerNote` on THE SYSTEM SHALL store
`context.reciteTodo` as off for that run, so the guest sends no recitation note.
Proves: the-host-plan-note-reaches-the-model-when-the-switch-is-on
Status: met

**LV-R14** WHEN the broker serves a request that the observer classified as main, for a run with
`context.ledgerNote` on whose thread has at least one plan row THE SYSTEM SHALL append, after the
observer has seen the request and before the provider or mock gets it, exactly one user message in
the recitation shape (`NOTE_LABEL` first) with the note-lane hint, so the observer never records it
and the moving cache mark sits before it.
Proves: the-host-plan-note-reaches-the-model-when-the-switch-is-on; Unproven (unit test: vam-inference::broker::the_host_note_is_appended_after_the_observer)
Status: met

**LV-R15** WHEN the switch is off, the run has no plan rows on its thread, or the request is a
summary, advisor, judge, helper or document-reader exchange THE SYSTEM SHALL add no note.
Proves: the-host-plan-note-reaches-the-model-when-the-switch-is-on; Unproven (unit test: vam-inference::broker::no_host_note_on_side_lanes)
Status: met

**LV-R16** WHEN vamd renders the note THE SYSTEM SHALL write only fixed-shape lines: a header
`Board v<version> (from vamd):`, one line per plan row `<position>. [<state>] <content> (<assignee>)`
with content cut to 120 bytes on a character boundary, and one `Waiting: background job for step
<step> is ready for review` line per background job of the run in review; total at most
`NOTE_PLAN_CAP` bytes, dropping completed rows first and never cutting a line.
Proves: the-host-plan-note-reaches-the-model-when-the-switch-is-on; Unproven (unit tests: vam-orchestrator::ledger_note::the_note_has_fixed_lines, the_note_drops_done_rows_first_and_never_cuts_a_line)
Status: met

**LV-R17** WHEN vamd renders the note THE SYSTEM SHALL read only the thread's `run_plans` rows and
the run's `background_jobs` rows through the work ledger store; the renderer module SHALL hold no
handle to the memory tool, the memory broker or the pinned brief (N6).
Proves: Unproven (unit test: vam-orchestrator::ledger_note::the_renderer_imports_no_memory_path)
Status: met

**LV-R18** WHEN rendering the note fails THE SYSTEM SHALL send the request without a note and
log the error; the run goes on.
Proves: Unproven (unit test: vam-inference::broker::a_failed_note_sends_the_request_unchanged)
Status: met

**LV-R19** WHEN LV2 ships THE SYSTEM SHALL list `context.ledgerNote` (default off, LV2) in the
lever inventory of `design/harness.md` and describe it on the docs page `runtime/agent.md`.
Proves: Unproven (docs; checked in the spec review)
Status: met

## Scenarios (new)

- `the-host-plan-note-reaches-the-model-when-the-switch-is-on`: a plan with a marker step is written
  with `todo_write`; a later chat on the same thread with default switches gets no reply that saw
  the host note (the mock matches on `from vamd`), and one with `harness: { context: { ledgerNote:
  true } }` does.

No model cost (mock provider), `needs: process`.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-11 | LV-R16 | A | orchestrator | LV2 wave | Step content and assignee are folded to one line (whitespace collapsed); the assignee is cut to 64 bytes; a job with no step reads `Waiting: a background job is ready for review`. |
| 2026-12-12 | LV-R13 | A | coordinator | release review | The recorded overrides follow the forced `reciteTodo: false`: it is an override only when the profile's value differs. |
| 2026-12-29 | LV-R14 | B | Roshan 2026-12-28 (ME4 spec) | ME4 | A memory note may come before the plan note, which stays last; the cache mark sits before both (ME-R411, `spec/features/memory/12-memories-with-the-message.md`). |
