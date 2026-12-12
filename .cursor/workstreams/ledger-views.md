# Workstream: Ledger as views (harness lane 14)

```yaml
status: released
slug: ledger-views
current_phase: LV1-LV3 shipped 2026-12-12 (#466, #467, #468); open: paid benchmark rows before any default flips
design_docs:
  - design/ledger-views.md
specs:
  - spec/features/ledger-views/1-ledger-view-and-export.md
  - spec/features/ledger-views/2-host-plan-note.md
  - spec/features/ledger-views/3-job-mode.md
```

## Goal

The ledger is host truth about work, read as views over the tables vamd already keeps (harness
decision 9, rule N0). LV1: a typed work ledger read on demand, and `ledger.json` in the evidence
pack. LV2: `context.ledgerNote`, vamd adds the thread's board as an unstored note to main requests.
LV3: `loop.jobMode`, each step of a long own plan runs as a fresh context on the job lane. Branch
`feat/ledger-views` (VAM only).

## Out of scope

Design section 9 and each spec's "Out of scope": new routes or tables, text copies in the ledger,
memory pushed by the host (N6), any default turned on without a benchmark row, App or Squrell App UI.

## Locked decisions

1. Harness decision 9 and N6: the ledger and the plan note carry host facts only, never memory text.
2. Harness decision 3: `context.ledgerNote` and `loop.jobMode` ship off; a default needs a paid row.
3. H1 (Roshan, 2026-12-09): job mode allowed; "No second agent loop" reworded to one loop with job mode inside it.
4. Proto `ContextHint.Lane.LANE_JOB = 6` approved by Roshan 2026-12-12.

## Follow-ups

- Job requests on the helper role's model; `jobMode {steps, fellBackAt}` receipt block; resume a job step after a crash (LV3 short of design).
- Job mode and approvals: a job step that needs an approval fails the run clearly (the suspend tail is checked against the main lane); make suspend lane-aware or leave job mode first.
- Job lane completeness: the last tool results of a step completed in a tool round, and a failed job reply append noted as a gap.
- Paid benchmark rows for `context.ledgerNote` and `loop.jobMode` on Roshan's Mac before any default.
- Full-text training export (H5, opt-in).

## Progress log

| Date | Change | Scenarios | Notes |
|---|---|---|---|
| 2026-12-11 | LV1 work ledger + `ledger.json` (#466) | 2 new green | gap_notes rows read through `gap_notes::ledger_rows` (GN-R52) |
| 2026-12-11 | LV2 host plan note (#467) | 1 new green | broker step 5e |
| 2026-12-12 | LV3 job mode (#468) | 2 new green | review fix: vamd refuses a job label it did not record |
