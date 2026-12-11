---
feature: judge-advisor
code: JA
lane: feat/judge-advisor
phase: JA2
title: Advisor
status: shipped
shipped: 2026-12-11
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z); wire lanes and receipt fields approved by Roshan 2026-12-10 18:07Z
approved_at: 2026-12-10
verified_at: 2026-12-10  # VAM #436 merge ba08bbf; spec review passed with notes; follow-ups in #439
design: design/judge-advisor.md (sections 2, 3, 4, 5, 6, 8 row JA2)
tracker: .cursor/workstreams/judge-advisor.md
depends_on: JA1 verified (VAM #430, merge 4560218)
new_routes: []
changed_routes: []
new_protocol:
  - ContextHint.Lane LANE_ADVISOR = 4: approved by Roshan 2026-12-10 18:07Z (design question 5).
  - RunReceipt.review gains advisor_calls and advisor_triggers (inside ReceiptReview, approved with RunReceipt.review 2026-12-10 18:07Z).
locked_decisions_relied_on:
  - M1: roles from the allowed list; no roles = one model, as today.
  - Harness "no second agent loop": the advisor is one call, not a loop.
  - Memory rule 2b (N0): the advisor gets the frozen brief read-only and never calls remember.
  - Harness decision 6: the harness never loosens security.
  - JA-R13: vamd, not the guest, decides which model serves a lane.
---

# JA2: Advisor

## Intent

When a run with an advisor gets stuck (a loop warning, or one invalid call before the repair budget
ends), the guest asks the advisor once, with no tools, and adds its advice as one harness message.
vamd picks the advisor model from the run's resolved roles, strips tools, caps the reply and counts
the calls on the receipt.

## Out of scope

- The judge and the "failed judge" trigger (JA3). First plan and an `ask_advisor` tool (later list).
- Advisor fallback to another model; org default roles; App switch for roles.
- New routes, tables, events or built-in tools.

## Requirements

**JA-R14** WHEN a run starts with an advisor in `inputs.model_roles` and the caller's raw
`inputs.harness` has no `loop.escalate` key THE SYSTEM SHALL write `loop.escalate: true` into the
run's stored harness (so the receipt shows it); WHEN the run has no advisor it SHALL store
`loop.escalate: false` whatever the caller sent. `rule_for("loop.escalate")` becomes `Free`.
Proves: the-advisor-helps-after-a-loop-warning, a-run-without-an-advisor-never-escalates; harness.rs `escalate_and_verify_before_finish_are_free_switches_off_by_default`
Status: met

**JA-R15** WHEN `loop.escalate` is on and the loop detector warns, or a tool's invalid-call streak
reaches one below `calls.repairBudget` THE SYSTEM SHALL, after that round's tool results are in, send one request labelled `LANE_ADVISOR`
holding: the fixed advisor system prompt (a `vam-spec` constant), the frozen brief (the pinned
context from host-written `inputs.hook_context`, left out when empty), the person's request and
steers, the plan items and states from `.vam/agent/todos.json` (none when `todo_write` is not
offered), the last 3 rounds (results capped at 2 KB each), and the trigger, with no tools. A
repair trigger needs `calls.repairBudget` of 2 or more and fires once per streak; a warning and a
repair trigger in the same round make one call recording one trigger (`loop_warning`).
Proves: the-advisor-helps-after-a-loop-warning, the-advisor-helps-before-the-repair-budget-ends
Status: met

**JA-R16** WHEN the advisor answers THE SYSTEM SHALL add its text as one user-role harness message
beginning `Advice from a stronger model (not from the person):`, after the loop warning observation
where there is one, and carry on; the advice SHALL never be ingested as memory.
Proves: the-advisor-helps-after-a-loop-warning
Status: met

**JA-R17** WHEN the broker receives a request labelled `LANE_ADVISOR` THE SYSTEM SHALL serve it only
when the thread recorder classifies it `ExchangeLane::Advisor` (no tools, and the first system
message equals the fixed advisor prompt exactly) and the host-read `RolePlan` (which gains
`advisor`) names an advisor; it then goes to that advisor's model with output capped at 1,024
tokens and spend checked like any call, and is recorded on its own `advisor` lane with parent
`main`, never moving the main head or counting as a divergence. The call asks for thinking off
(on Claude, where thinking cannot be switched off, the lowest effort), and a failed call never
moves the run to another model. Otherwise it SHALL refuse with `PERMISSION_DENIED` and call no
provider.
Proves: broker.rs `an_advisor_call_goes_to_the_runs_advisor_with_its_trigger`, `an_advisor_call_without_an_advisor_or_host_recognition_is_refused`, `side_calls_turn_thinking_off_or_down`, `a_failing_advisor_call_never_switches_the_run_model`; thread_recorder tests `advisor_and_judge_exchanges_get_their_own_lanes_and_never_move_main`; a-run-without-an-advisor-never-escalates
Status: met

**JA-R18** WHEN a task has already made 3 advisor calls (made, failed or refused all count), or the
run 10, THE SYSTEM SHALL make no more: the guest stops asking, and the broker refuses past 10 with
`RESOURCE_EXHAUSTED`. The run cap counts the advisor calls vamd recorded for the run (its
`run_models` rows) plus the session's own, so it holds across a park and a new session; the guest's
per-task count restarts on resume.
Proves: review.rs `the_advisor_stops_at_three_calls_a_task_and_never_without_escalate`; broker.rs `advisor_calls_stop_at_the_run_cap`, `the_run_cap_counts_calls_recorded_before_the_session`; run_facts.rs `role_calls_sum_a_runs_rows_for_one_role`
Status: met

**JA-R19** WHEN an advisor call fails, times out, is refused, or is skipped by the spend pre-flight THE
SYSTEM SHALL carry on exactly as it would have with no advisor (the loop warning stays; the repair budget still ends the task when reached).
Proves: a-failing-advisor-leaves-the-run-as-it-was
Status: met

**JA-R20** WHEN a receipt is built for a run that called the advisor THE SYSTEM SHALL show an
`advisor` model row with its cost and set `review.advisor_calls` (int32) and `review.advisor_triggers` (repeated string: `loop_warning`,
`repair` in JA2; JA3 adds `judge_fail`), from host records only.
Proves: the-advisor-helps-after-a-loop-warning
Contract: proto vam.v1.RunReceipt
Status: met

**JA-R21** WHEN the broker's role source answers `Unreadable` (the session is bound to a run but its
spec or model cannot be read) THE SYSTEM SHALL refuse every request with `PERMISSION_DENIED`,
named model or not; WHEN it answers `NoRun` (no run is bound to the session) requests keep today's
behaviour. `RoleSource` returns `NoRun`, `Unreadable` or `Plan` instead of an `Option`.
Proves: broker.rs `an_unreadable_run_is_refused_every_request`
Status: met

## New scenarios (W0)

`the-advisor-helps-after-a-loop-warning`, `the-advisor-helps-before-the-repair-budget-ends`,
`a-run-without-an-advisor-never-escalates`, `a-failing-advisor-leaves-the-run-as-it-was`.

## Notes for the build

- JA-R21 tightens JA1 at its spec review's should-fix (not in the design's JA2 row); it changes no
  route or field. Raised to the coordinator with this spec.
- Mock scripts: a loop warning comes from repeated identical calls with `loop.detect`; a repair
  streak from invalid arguments with `calls.validate` and `calls.repairBudget: 2`; the advisor's
  reply is picked by model name (JA-R12).
- The advisor request is a fresh context: the recorder must accept it without matching the main
  conversation, and classify it itself (JA-R13 pattern: `ExchangeLane::Advisor`).

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | JA-R17 | A | coordinator (harness delegation), 2026-12-10 | #439 | Advisor calls ask for thinking off (lowest effort on Claude, where it cannot be switched off), and a failed advisor call never triggers the run's fallback. |
| 2026-12-10 | JA-R18 | A | coordinator (harness delegation), 2026-12-10 | #439 | The run cap counts the run's recorded advisor calls (`run_models` rows) plus the session's own, not the session's broker state alone, so a park or a new session does not reset it. Calls refused before reaching a provider count only within their session. |
