---
feature: ledger views
code: LV
lane: ledger-views (branch feat/ledger-views)
phase: LV1
title: Ledger view and export
status: shipped
shipped: 2026-12-12
approved_by: coordinator for Roshan (harness drive, standing approval 2026-12-10 03:53Z), 2026-12-11
design: design/ledger-views.md (sections 2 LV1, 4, 5 first bullet, 6, 7 rows 1 and 6, 9 row LV1)
tracker: project files resourceful-harness/pages/design-ledger-views.md
new_routes: []
changed_routes:
  - GET /v1/runs/{run}/evidence gains one optional file, ledger.json, in its existing open `files` map (no shape change).
locked_decisions_relied_on:
  - Harness decision 9, ledger and memory rule (N0): the ledger is host truth about work, written by vamd; it holds no memory text.
  - Harness decision 6: the ledger grants nothing; Cedar still gates every call.
  - Plan review 3.4 (approved with the plan, 2026-12-09): ledger rows hold ids, not copies of text; one erase path; no fourth store.
  - H5 (Roshan, 2026-12-09): exports leave out memory results and the brief and honour erase; full-text training export needs an org opt-in (not built here).
  - Evidence pack T21/T23: trajectory and denial files keep types and digests only.
---

# LV1: Ledger view and export

Notes: line numbers are VAM `main` at `19c65f67`. "The pack" is the run evidence pack
(`crates/vam-orchestrator/src/evidence.rs`, `crates/vam-telemetry/src/evidence.rs`). The work
ledger is not the audit hash chain the pack already verifies (`verify_ledger_chain`); the new file
is named `ledger.json` and the code calls it the work ledger.

## Intent

vamd reads the records it already keeps for one run as one typed, time-ordered list of items that
point at their source rows, with ids, states and digests but no free text. The list is built on
demand, never stored, and is exported as `ledger.json` in the existing evidence pack.

## Out of scope

- Any new table, column, cache or file on the node for the ledger.
- Any new API route, CLI command, App switch or SDK method.
- The host plan note (LV2) and job mode (LV3).
- Free text of any kind in the ledger: messages, plan step text, tool arguments or results, memory hits, the brief, denial subjects or targets, gap-note subjects.
- A full-text or training export (H5, later, org opt-in).
- A person-facing ledger view in the app.

## Requirements

**LV-R1** WHEN vamd builds the work ledger for a run THE SYSTEM SHALL read only these sources for
that run and map each row to one item: `run_routes` (kind `route`), `run_plans` rows whose `run_id`
is the run (kind `step`), `run_decisions` (kind `decision`), `denials` (kind `denial`),
`effect_journal` (kind `effect`), `gap_notes` (kind `gap`), `background_jobs` whose
`parent_run_id` is the run (kind `background`), `run_suspend` (kind `suspend`), the run's stored
receipt review fields (kind `review`) and `run_receipts` (kind `receipt`). All of them live in the
workflow store that `assemble_evidence_pack` already reads. A `run_plans` row belongs to the run
named in its `run_id` column (the run that last wrote it). `review` and `receipt` come from the
newest receipt generation (`store.run_receipt`); a run with no receipt has neither item, and a
receipt with no `review` object has no `review` item.

| Kind | `ref.table` | `ref.key` | `at` from |
|---|---|---|---|
| route | run_routes | `run_id:seq` | picked_at |
| step | run_plans | `space_id:thread_id:step_id` | updated_at |
| decision | run_decisions | `run_id:seq` | decided_at |
| denial | denials | id | created_at |
| effect | effect_journal | `run_id:call_id` | updated_at |
| gap | gap_notes | id | created_at |
| background | background_jobs | job_id | created_at |
| suspend | run_suspend | run_id | created_at |
| review | run_receipts | `run_id:generation` | receipt created_at |
| receipt | run_receipts | `run_id:generation` | created_at |

Proves: a-run-export-carries-the-work-ledger; Unproven (unit test: vam-orchestrator::ledger::each_source_maps_to_its_kind, incl. no receipt and no judge)
Status: met

**LV-R2** WHEN an item is built THE SYSTEM SHALL give it exactly the fields `kind`,
`ref {table, key}`, `at` (unix ms), `state`, and where the source has them `step_id` and `digest`,
plus only the fixed, non-text fields listed per kind in design section 4 (for example route name,
tool name (`run_decisions.tool_name`, `effect_journal.tool`), disposition, effect class, reason code, judge verdict).
Proves: a-run-export-carries-the-work-ledger
Status: met

**LV-R3** WHEN a source row holds free text (plan step content or note, denial subject, target or
change, gap-note subject or fix change, background title, tool arguments or results, decision
target) THE SYSTEM SHALL leave the text out of the item and, for plan step content only, carry its
sha256 hex digest, computed from the `content` column (there is no stored digest), instead.
Model-chosen ids and names are kept out the same way: a plan step id travels as it is only when it
is a short plain id (letters, digits, `-`, `_`, `.`, at most 32), else as `sha256:` plus 16 hex; a
step's assignee travels only as its kind (`self`, `agent`, `person`, ...); a judge verdict outside
the known set reads `other`.
Proves: the-work-ledger-holds-no-message-or-step-text
Status: met

**LV-R4** WHEN the ledger is built THE SYSTEM SHALL order items by `at`, then kind, then
`ref.key`, so that two builds over the same rows give byte-identical JSON, and SHALL carry a
sha256 `digest` over the canonical item list.
Proves: Unproven (unit test: vam-orchestrator::ledger::two_builds_over_the_same_rows_are_identical)
Status: met

**LV-R5** WHEN the ledger is built THE SYSTEM SHALL read the rows at that moment and write nothing:
no table, column, row or file is created or changed for the ledger.
Proves: Unproven (unit test: vam-orchestrator::ledger::building_the_ledger_writes_nothing)
Status: met

**LV-R6** WHEN a run's evidence pack is fetched with `GET /v1/runs/{run}/evidence` (or
`vam evidence export`) for a finished run THE SYSTEM SHALL include `ledger.json` holding
`{version: 1, runId, items, partial, digest}` and list its sha256 in `manifest.json`.
Proves: a-run-export-carries-the-work-ledger
Status: met

**LV-R7** WHEN `vam evidence verify` checks a pack THE SYSTEM SHALL treat `ledger.json` as an
optional hashed file: checked when present, a pack without it still verifies, and a pack that
lists it but lacks it, or holds it without a manifest hash, fails.
Proves: a-run-export-carries-the-work-ledger; Unproven (unit tests beside `a_pack_without_a_receipt_still_verifies`: vam-telemetry::evidence::a_pack_without_a_ledger_still_verifies, a_listed_but_missing_ledger_fails, an_unhashed_ledger_fails). Build note: add `FILE_LEDGER` to `OPTIONAL_HASHED_FILES` and export it.
Status: met

**LV-R8** WHEN a source table is missing or a row cannot be read, or the run has more than 10,000
items THE SYSTEM SHALL leave those items out, set `partial: true`, and still return the pack.
Proves: Unproven (unit test: vam-orchestrator::ledger::an_unreadable_source_marks_the_ledger_partial)
Status: met

**LV-R9** WHEN the run's Space is erased by the existing path (`erase_space_rows`, which removes its
`run_routes`, `run_plans`, `gap_notes`, `run_suspend` and background rows) THE SYSTEM SHALL show no
item for a removed row in a later ledger or export. Decisions, denials and effects are not erased
today; their items carry no text (LV-R3), and receipts are insert-only and signed by design.
Proves: Unproven (unit test: vam-orchestrator::ledger::erased_rows_leave_the_ledger)
Status: met

**LV-R10** WHEN the evidence route is called for a run still in flight THE SYSTEM SHALL answer
409 as today, and who may fetch the pack SHALL stay as today.
Proves: Unproven (existing behaviour; existing test: vam-orchestrator tests/evidence_pack_test.rs unfinished_run_without_attestation_returns_409)
Status: met

**LV-R11** WHEN LV1 ships THE SYSTEM SHALL document `ledger.json` in `design/run-receipt.md` (export
row) and the docs page `security/run-receipt.md`, cite LV1 as the ledger in `design/harness.md`
decision 9, and mark "board as ledger items" done in `design/task-board.md`.
Proves: Unproven (docs; checked in the spec review)
Status: met

## Scenarios (new)

- `a-run-export-carries-the-work-ledger`: a plain agent writes a three-step plan with `todo_write`,
  makes one allowed tool call and one denied call (mock replies); after the run the pack verifies
  offline and `ledger.json` has items of kinds `step`, `decision` and `receipt` (denials are proven
  by the unit test `each_source_maps_to_its_kind`).
- `the-work-ledger-holds-no-message-or-step-text`: the prompt, a plan step and its note carry a
  unique marker; `ledger.json` lacks the marker.

Both need one new engine check that reads `ledger.json` from the fetched pack (kinds present,
marker absent). No model cost (mock provider), `needs: process`.

## Beyond the design (spec-level detail, approved with this spec)

- The 10,000-item cap and `partial` on overflow (safety limit for very long runs).
- The item order and the `{version, runId, items, partial, digest}` wrapper.
- Design section 7 says source rows go with Space erase; on main only four of the sources do (LV-R9). Decisions, denials and effects keep ids and digests only, so no text outlives an erase through the ledger.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-11 | LV-R6, LV-R11 | A | orchestrator | LV1 wave | The evidence route is not in `docs/api/openapi.yaml`; documented on the docs page `security/run-receipt.md` instead. |
| 2026-12-11 | LV-R3, LV-R8 | A | orchestrator | LV1 wave | Spec review: step ids, assignee names and verdicts could carry model text, now kept out; an unreadable row (not only a whole source) is left out and marks the ledger partial. |
| 2026-12-11 | Scenarios | A | orchestrator | LV1 wave | Scenario 1 proves `step`, `decision`, `receipt` (denial by unit test); scenario 2 checks `ledger.json` only. |
| 2026-12-12 | LV-R3, LV-R8 | A | coordinator | release review | Effect keys pass the model-chosen call id through the plain-id rule; an unreadable stored receipt document keeps the receipt item and marks the ledger partial. |
