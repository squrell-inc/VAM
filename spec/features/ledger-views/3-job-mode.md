---
feature: ledger views
code: LV
lane: ledger-views (branch feat/ledger-views)
phase: LV3
title: Job mode for long tasks
status: shipped
shipped: 2026-12-12
approved_by: coordinator for Roshan (standing harness drive), 2026-12-12; proto value LANE_JOB approved by Roshan 2026-12-12 03:34Z
design: design/ledger-views.md (sections 2 LV3 and its state diagram, 4 switches, 5 third bullet, 6 job mode bullet, 7 rows 3 to 5 and 7, 8 harness row, 9 row LV3, question 1)
tracker: project files resourceful-harness/pages/design-ledger-views.md
new_routes: []
changed_routes: []
proto_changes:
  - inference.proto ContextHint.Lane gains LANE_JOB = 6 (approved by Roshan on the design card, 2026-12-12, as covered by H1).
locked_decisions_relied_on:
  - H1 (Roshan, 2026-12-09): job mode for long tasks; offline benchmark first, then long tasks only. Changes harness.md "No second agent loop".
  - Harness decisions 1, 3 and 6: a named switch recorded on the run; default only with a benchmark row; Cedar still gates every call.
  - Harness decision 9 and N6: the plan note is ledger; job contexts never carry memory hit text pushed by the host.
  - A2: raw harness switches only through the bench path; App keys cannot set them.
---

# LV3: Job mode for long tasks

Notes: line numbers are VAM `main` at `19c65f67` plus LV1 and LV2. "The loop" is
`run_react_loop` in `crates/vam-runtime/src/agent.rs`; "the recorder" is `thread_recorder.rs`.

## Intent

With `loop.jobMode: long`, once the agent's plan has at least `loop.jobMinSteps` (default 4) open
steps assigned to itself, the same loop stops sending its whole transcript. For each such step it
sends a fresh, small request: the system blocks, the person's request, the plan, and "do step N
only". Tool calls run exactly as today. When the steps are done, the loop goes back to the main
transcript with one message of step results and finishes as usual (judge included). Job turns are
recorded on their own lane of the thread log.

## Out of scope

- Turning job mode on by default, or for any run outside the raw harness (needs a paid benchmark row on Roshan's Mac).
- Serving job requests on the helper role's model (tracked; first cut uses the run's model).
- A separate triage or plan job; parallel steps; steps assigned to others (they keep today's hand-off tools).
- Any new tool, route or table.

## Requirements

**LV-R20** WHEN a run's harness is resolved THE SYSTEM SHALL offer `loop.jobMode` (`off` or `long`,
default `off`) and `loop.jobMinSteps` (2 to 20, default 4), both left out of the stored record while
at their defaults and settable only through the raw harness (A2).
Proves: Unproven (unit test: vam-spec::harness::job_mode_is_off_and_left_out_by_default)
Status: met

**LV-R21** WHEN `loop.jobMode` is `long` and, after a tool round, the agent's todo list holds at
least `jobMinSteps` steps that are not completed and are assigned to the agent itself THE SYSTEM
SHALL keep a copy of the main transcript as it stands and enter job mode on the first such step.
Proves: a-long-plan-runs-step-by-step-in-job-mode
Status: met

**LV-R22** WHILE in job mode THE SYSTEM SHALL send each model request as: the run's system
messages, the task's first user message, one user message holding the plan (as `read_plan` renders
it) and the line "Do step <id> only: <content>. When it is done, mark it completed with todo_write
and reply with one result line.", followed only by the turns of the current step, with the
`LANE_JOB` hint and the step id in the hint's `reason`.
Proves: a-long-plan-runs-step-by-step-in-job-mode; Unproven (unit test: vam-runtime::job_mode::job_request_holds_only_the_current_step)
Status: met

**LV-R23** WHEN the current step is completed on the todo list, or the model ends a step's turn with
text and no tool calls, THE SYSTEM SHALL keep the text's first line (at most 200 bytes) as the step
result and start the next open own step with a fresh request; WHEN no open own step is left it SHALL
go back to the kept main transcript plus one user message listing each step's result line, and go on
as a normal main turn.
Proves: a-long-plan-runs-step-by-step-in-job-mode
Status: met

**LV-R24** WHEN a step ends twice without being marked completed, or a job request fails, THE SYSTEM
SHALL leave job mode, go back to the kept main transcript plus one user message naming the step it
stopped at, and go on in the main loop.
Proves: a-job-step-that-fails-twice-falls-back
Status: met

**LV-R25** WHEN the recorder sees a request with the `LANE_JOB` hint THE SYSTEM SHALL record its
messages on the lane `job:<id>` (id made plain as in LV-R3, parent `main`), leave the main lane
untouched, answer it as a job exchange, and the broker SHALL serve it on the run's model with its
tools, counting each call under the role `job`.
Proves: a-long-plan-runs-step-by-step-in-job-mode; Unproven (unit test: vam-orchestrator::thread_recorder::a_job_request_goes_to_its_own_lane)
Status: met

**LV-R26** WHILE in job mode THE SYSTEM SHALL not offer the `memory` tool in job requests, and the
host plan note (LV2) SHALL not be added to them (the job request already carries the plan).
Proves: Unproven (unit tests: vam-runtime::job_mode::job_requests_offer_no_memory_tool, vam-inference::broker::no_host_note_on_job_requests, vam-orchestrator::thread_recorder::a_job_request_goes_to_its_own_lane)
Status: met

**LV-R27** WHEN a run made job calls THE SYSTEM SHALL show them on the receipt as a model row with
role `job`, and `review.jobCalls` with their count.
Proves: a-long-plan-runs-step-by-step-in-job-mode
Status: met

**LV-R28** WHEN LV3 ships THE SYSTEM SHALL change `design/harness.md` "No second agent loop" to
"One loop; job mode (LV3) runs long tasks' steps as fresh contexts inside it", list `loop.jobMode`
in the lever inventory, and describe it on `runtime/agent.md`.
Proves: Unproven (docs; checked in the spec review)
Status: met

## Scenarios (new)

- `a-long-plan-runs-step-by-step-in-job-mode`: with `harness: { loop: { jobMode: long, jobMinSteps: 2 } }`
  the mock writes a two-step plan; each step's request holds "Do step 1 only" / "Do step 2 only" and
  not the other step's turns (the mock answers on those lines and on a marker from step 1 being
  absent in step 2); the final reply follows the results message; the receipt shows `review.jobCalls`.
- `a-job-step-that-fails-twice-falls-back`: step 1 is answered twice with text and never completed;
  the main transcript gets "Job mode stopped at step 1." and the run finishes in the main loop.

No model cost (mock provider), `needs: process`.

## Short of the design (approved with this spec)

- Job requests use the run's model; the helper role is a tracked follow-up (design section 6 said the helper's model if set).
- The receipt shows `review.jobCalls` and a `job` model row instead of `jobMode {steps, fellBackAt}`; the fallback shows in the thread log (the step lane ends without the step completed).
- Resume after a crash mid-step goes back to the main transcript; the board shows which steps are done (design section 7 said the step restarts as a fresh job).

Tracked follow-ups: helper role for job requests, `jobMode {steps, fellBackAt}` receipt block, job resume; a job step that needs an approval (today the suspend tail is checked against the main lane, so the run fails clearly instead of parking); the last tool results of a step that completes in a tool round reach the job lane only through the step results message; a failed job reply append is not noted as a gap (as for advisor and judge replies).

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-12 | LV-R22, R24, R26 | A | coordinator | LV3 PR | The guest unit tests live in the new module `vam-runtime::job_mode` (the loop has no unit seam); LV-R24 is proven by the new scenario `a-job-step-that-fails-twice-falls-back`. |
| 2026-12-12 | LV-R23 | A | coordinator | LV3 PR | Read with LV-R24: a step advances when it is completed (after a tool round or a text end); a text end without completion starts the step again once, then job mode ends. |
| 2026-12-12 | LV-R21 | A | coordinator | LV3 PR | Details the spec left open: "open" means pending or in progress (blocked is not open); job mode starts once per task; while in job mode a steer waits for the main transcript, compaction and turn commits are not run (a provider limit ends job mode). |
| 2026-12-12 | LV-R23, R24, R25 | A | coordinator | LV3 PR | Review details: a canceled step counts as done; the loop detector is cleared on each step change; a forced finish (no more tool calls) ends job mode at once; the results and fallback messages end with one line telling the model to go on; vamd refuses a job label it did not record on a job lane (an unrecorded reply would land on the main lane). |
| 2026-12-12 | LV-R22, R24, R26, R27 | A | coordinator | release review | Release review (CodeRabbit) fixes: a job request never offers `task_complete` and the guest answers one without running it; no resample and no result clearing in a job step (the step id and recorded turns stay as sent); the task message is rebuilt from the instruction when compaction removed it; the iteration limit inside a job step fails the task instead of answering with a step reply; a failed job call is counted under role `job`. |
