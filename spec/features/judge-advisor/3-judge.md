---
feature: judge-advisor
code: JA
lane: feat/judge-advisor
phase: JA3
title: Judge
status: shipped
shipped: 2026-12-11
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z); wire lanes and receipt fields approved by Roshan 2026-12-10 18:07Z
approved_at: 2026-12-10
verified_at: 2026-12-10  # VAM #436 merge ba08bbf; spec review passed with notes; follow-ups in #439
design: design/judge-advisor.md (sections 2, 3, 4, 5, 6, 7, 8 row JA3)
tracker: .cursor/workstreams/judge-advisor.md
depends_on: JA1 verified; JA2 (advisor lane and the failed-judge trigger)
new_routes: []
changed_routes: []
new_protocol:
  - ContextHint.Lane LANE_JUDGE = 5: approved by Roshan 2026-12-10 18:07Z (design question 5).
  - ReceiptReview gains judge_verdict and judge_calls (approved with RunReceipt.review 2026-12-10 18:07Z).
locked_decisions_relied_on:
  - Harness "no second agent loop": the judge is one call.
  - Memory rule 2b (N0): the judge gets the frozen brief read-only.
  - Harness decision 3: no lever on by default without a benchmark row (judge off by default).
  - JA-R13: vamd decides which model serves a lane.
---

# JA3: Judge

## Intent

With `loop.verifyBeforeFinish` on, before a run finishes a deliverable or a plan of two or more
steps, a fresh-context judge with no tools checks the work. A first fail sends the reasons back
into the loop (and asks the advisor once, if there is one); a second fail lets the run finish. vamd
reads the verdict itself and puts it on the receipt.

## Out of scope

- Judge with read-only tools; judge on by default (needs a paid benchmark row); a gap-note kind
  `judge_fail` unless lane 9's gap notes are on main when JA3 builds (else tracked).
- New routes, tables, events or built-in tools.

## Requirements

**JA-R22** WHEN `loop.verifyBeforeFinish` is not set THE SYSTEM SHALL treat it as off; the lever becomes
free (built) and can be turned on by `inputs.harness` or App switches.
Proves: a-run-without-the-judge-finishes-as-before
Status: met

**JA-R23** WHEN `loop.verifyBeforeFinish` is on and the model wants to finish (a text-only reply or
`task_complete`) after calling `page_publish` in this task, or with a plan of 2 or more items THE
SYSTEM SHALL first send one request labelled `LANE_JUDGE` with no tools, holding the fixed judge prompt
(a `vam-spec` constant), the frozen brief (pinned context from `inputs.hook_context`, left out when
empty), the person's request and steers, the final answer, the plan items and states from
`.vam/agent/todos.json` (none when `todo_write` is not offered, so the plan counts as 0 items), the
pages published in the task (title and first 4 KB), and evidence (tool names and capped results, at
most 12 KB in all); a short task with neither SHALL finish unjudged. The judge runs after the
claim re-prompt and the playbook finish check have accepted the finish and after the inbox peek
finds nothing, and never on the task's last iteration or a forced finalize. At most 2 judge calls
per task.
Proves: the-judge-passes-a-good-deliverable, a-short-answer-is-not-judged
Status: met

**JA-R24** WHEN the broker receives a request labelled `LANE_JUDGE` THE SYSTEM SHALL serve it only when
the recorder classifies it `ExchangeLane::Judge` (no tools, first system message equals the fixed
judge prompt), on the run's advisor model if `RolePlan` names one, else on the run's model, with
output capped at 512 tokens, thinking off (on Claude the lowest effort) and spend checked like any
call, a failure never moving the run to another model; record it on its own `judge` lane with
parent `main`, never moving the main head; and refuse past 6 judge calls per run (made, failed or
refused all count; counted from the run's recorded judge calls plus the session's own, so it holds
across a park and a new session) with `RESOURCE_EXHAUSTED`.
Proves: broker.rs `the_judge_runs_on_the_runs_model_without_an_advisor_and_its_verdict_is_read`, `the_judge_runs_on_the_advisor_when_there_is_one`, `the_run_cap_counts_calls_recorded_before_the_session`, `side_calls_turn_thinking_off_or_down`; run_facts.rs `role_calls_sum_a_runs_rows_for_one_role`; thread_recorder tests `advisor_and_judge_exchanges_get_their_own_lanes_and_never_move_main`
Status: met

**JA-R25** WHEN the judge replies THE SYSTEM SHALL read it as `{"verdict":"pass"|"fail","reasons":[...]}`
(at most 5 reasons of at most 200 characters, the JSON asked for in the prompt; no response-format
field is added to the wire); anything else counts as `error`. vamd parses the same reply itself for the receipt.
Proves: judge_advisor.rs parser tests; receipt.rs `the_receipt_review_reads_advisor_and_judge_rows`
Status: met

**JA-R26** WHEN the first verdict of a task is `fail` THE SYSTEM SHALL add the reasons as one harness
message (`A reviewer found problems (not from the person): ...`), ask the advisor once if the run
has one (trigger `judge_fail`), and continue the loop; at the next finish it SHALL judge once more
and then finish whatever the verdict.
Proves: the-judge-sends-work-back-once
Status: met

**JA-R27** WHEN the judge call fails, times out, is refused, is skipped by the spend pre-flight, or its
reply is `error` THE SYSTEM SHALL finish as it would have without the judge. After a guest crash or
park during judging, the next finish is judged again within the run cap.
Proves: a-failing-judge-lets-the-run-finish
Status: met

**JA-R28** WHEN a receipt is built THE SYSTEM SHALL set `review.judge_verdict` (`""`, `pass`,
`fail_then_pass`, `fail`, `error`) and `review.judge_calls` from the host's own reading of judge
exchanges, and show a `judge` model row with its cost.
Proves: the-judge-sends-work-back-once, the-judge-passes-a-good-deliverable
Contract: proto vam.v1.RunReceipt
Status: met

`review.advisor_triggers` gains the value `judge_fail` in this phase.

## Notes for the build

- Mock scripts pick the judge's reply by a `systemContains` match on the judge prompt marker,
  since with no advisor the judge runs on the run's own model.

## New scenarios (W0)

`the-judge-passes-a-good-deliverable`, `the-judge-sends-work-back-once`, `a-short-answer-is-not-judged`,
`a-failing-judge-lets-the-run-finish`, `a-run-without-the-judge-finishes-as-before`.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | JA-R24 | A | coordinator (harness delegation), 2026-12-10 | #439 | Judge calls ask for thinking off (lowest effort on Claude); the run cap of 6 counts the run's recorded judge calls (`run_models` rows) plus the session's own, so a park or a new session does not reset it; a failed judge call never triggers the run's fallback. |
