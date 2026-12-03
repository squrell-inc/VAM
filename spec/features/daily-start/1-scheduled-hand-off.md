---
feature: daily-start
code: DS
lane: feat/daily-start
phase: DS1
title: Scheduled hand-off
status: shipped
shipped_at: 2026-12-03  # release PR feat/daily-start into main
verified_at: 2026-12-03  # W0 VAM #299, W1 VAM #300; phase review passed
approved_by: Roshan
approved_at: 2026-12-03  # owner page questions 1 and 2 taken as recommended
design: design/daily-start.md (sections 2, 3 issue 1, 5, 6, 7, 8, 9 row DS1, 10)
tracker: .cursor/workstreams/daily-start.md (made at /build)
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - Locked decision 2 / PA-R204 is amended, approved by the owner 2026-12-03 (design section 8): a run whose source is exactly the schedule broker may call delegate_run.
  - Owner decision 14 of PA3 (queued caller re-check) is extended, approved 2026-12-03 (design Q1): a schedule grant copy is re-checked as a grant.
  - PA-R218 loop guard unchanged: schedule tools stay refused in every sourced run.
  - PA3 decision 12 unchanged: no run.finished for child or report runs; no "brief ready" notification (design Q2).
  - No per-agent permission targets; each agent's own policy decides ask or allow (locked 3).
  - Delegations per task default 4, 24-hour queue limit, depth one (locked 5).
  - No new route, table, column, field, proto message or Jig (design sections 4 and 5).
---

# DS1: Scheduled hand-off

Notes: line numbers are `feat/primary-agent` at `48eb731`, which the primary-agent release
(VAM #297) brings to `main`. Refusal codes are typed tool-error prefixes, as in PA3.

## Intent

A run that the person's schedule started may hand read-only jobs to other agents with
`delegate_run`, under the assistant's own policy. The children and the report turn keep the
person's permissions even when they start later, so the brief arrives on the routine thread.

## Out of scope

- The Squrell PA 1.1.0 listing and the `squrell-routines` skill (DS2, vam-marketplace).
- Deploy, listing release and the pilot test (DS3).
- Any new notification, including "brief ready" (design Q2), and any Squrell App screen.
- Delegation from any other trigger, from a child, from a report turn or from a shared App run.
- Any change to schedule tools, the schedule broker, onBusy or missed-fire handling (LATEST is
  today's behaviour, design Q6).
- New routes, tables, columns, fields, proto messages or Jig cards.

## Requirements

**DS-R1** WHEN `delegate_run` runs in a run whose `runs.source` is exactly `broker:vam.schedule`
and which is not a shared App's run THE SYSTEM SHALL pass the run-source check and apply the
existing checks, the assistant's own policy and the approval card unchanged (PA-R202, PA-R205 to
PA-R209), today refused at `delegation.rs:568-572`.
Proves: a-scheduled-assistant-hands-work-off-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::a_schedule_started_run_may_delegate)
Status: met

**DS-R2** WHEN `delegate_run` runs in any other run whose `runs.source` is not NULL (another
broker, `delegate:`, `report:`) or in a shared App's run, scheduled or not, THE SYSTEM SHALL refuse
it with `delegate_not_from_person:` and the text "only a run a person or their schedule started may
hand a job to another agent".
Proves: a-delegated-agent-cannot-delegate-again (existing, stays green); Unproven (unit test: vam-orchestrator::delegation::refused_in_other_trigger_child_report_and_app_runs, replacing refused_in_schedule_and_report_runs and adding a schedule-started shared App run)
Status: met

**DS-R3** WHEN a run whose source is `broker:vam.schedule`, or its child or report run, calls a
loop-guarded tool such as `schedule_create` THE SYSTEM SHALL keep refusing it with the loop guard
message (PA-R218 unchanged).
Proves: Unproven (unit test: vam-orchestrator::grants::loop_guard_refuses_delegate_and_report_runs, existing, stays green)
Status: met

**DS-R4** WHEN a stored caller copy that carries a trigger grant credential and whose source is
`delegate:` or `report:` is re-checked (`QueuedCaller::to_caller`, `inbox.rs:152`; used by a
queued child start, `api/queue.rs:217`, an immediate child start, `delegation.rs:1564`, a report
turn, `delegation/report.rs:310`, and a report start, `delegation/report.rs:999`) THE SYSTEM
SHALL re-check it as a grant with the same gate as a queued fire (`gateway.rs:1032`): the grant
exists for that person and is not revoked or expired, the schedule broker is still enabled, and
the person is active and may still start runs; and give it the scopes of the
person's live role (`default_scopes_for_role`, as at the fire, `gateway.rs:667`), never the grant
read as an API key.
Proves: a-scheduled-assistant-hands-work-off-and-reports-back (report turn), a-scheduled-hand-off-to-a-busy-space-waits-and-reports (queued child); Unproven (unit test: vam-orchestrator::inbox::a_schedule_grant_copy_is_rechecked_as_a_grant_with_the_live_role)
Status: met

**DS-R5** WHEN that re-check finds the grant revoked, expired or gone (the schedule deleted), the
broker disabled (inherited from the queued-fire gate, owner decision 1), or the person deactivated THE SYSTEM SHALL start nothing: a queued child is recorded `not_started`
(PA-R217) and a due report is marked undelivered with `vam.v1.delegation.report_undelivered`
(PA-R230), the same rule as a revoked key (owner decision 14).
Proves: Unproven (unit tests: vam-orchestrator::delegation::a_queued_child_of_a_deleted_schedule_is_not_started, vam-orchestrator::delegation::a_report_of_a_deleted_schedule_or_deactivated_person_is_undelivered, vam-orchestrator::delegation::a_disabled_schedule_broker_stops_queued_children_and_reports)
Status: met

**DS-R6** WHEN a scheduled run hands off THE SYSTEM SHALL record the child with `runs.source`
`delegate:<scheduled run id>` in a new thread of the target, deliver the report turn on the
scheduled run's own thread with source `report:<childRunId>` and `author.kind: your_agent`, and
issue receipts where the scheduled run carries `requestTrigger` and `delegations[]`, the child
`requestDelegate` and the report `requestReports` (PA-R219, PA-R220, PA-R227, PA-R231 applied).
Proves: a-scheduled-assistant-hands-work-off-and-reports-back
Status: met

**DS-R7** WHEN a scheduled hand-off's target agent is no longer usable by the person, or the
routine Space or thread is gone, THE SYSTEM SHALL apply PA-R207, PA-R217 and PA-R230 unchanged
(`agent_access_required:` at the call, `not_started` if queued, report undelivered).
Proves: Unproven (unit tests, existing, stay green: vam-orchestrator::delegation::a_queued_child_is_not_started_when_access_is_removed_the_key_revoked_or_the_user_deactivated, vam-orchestrator::delegation::undelivered_report_is_an_outbox_event)
Status: met

**DS-R8** WHEN DS1 ships THE SYSTEM SHALL say in `docs/src/content/docs/runtime/tools.md`
(Delegating to another agent) that a run a schedule started may delegate and every other sourced
run may not, and record the PA-R204
amendment in the spec changes table of `spec/features/primary-agent/3-delegation.md`.
Proves: Unproven (docs only; the docs build checks the page)
Status: met

## Scenarios to add (pending)

- `a-scheduled-assistant-hands-work-off-and-reports-back`: given a member, the schedule broker, an
  assistant whose policy allows the schedule reads, asks for `schedule_create` and asks for
  `delegate_run` (new world piece `agent-that-schedules-and-delegates`, which also asks for
  `schedule_run_now`), and a plain second agent; when the member approves a daily schedule and,
  in the same turn, approves running it once now (a morning cannot be waited for), and at that
  fire approves the `delegate_run` card; then the child runs as the member in a new thread with a `delegate` task
  source, one report turn with source kind `report` and `author.kind: your_agent` runs on the
  routine thread and succeeds, and the scheduled run's receipt names the grant and the delegation.
- `a-scheduled-hand-off-to-a-busy-space-waits-and-reports`: as above, with the second agent's
  default Space busy at the fire; the tool answers `queued`, the child starts after the live task
  ends, and one report turn arrives on the routine thread.

## Build notes (no behaviour change)

- Keep the shared App check after the source check, so a scheduled run of a shared App stays
  refused (DS-R2).
- Reuse the queued-fire grant check (`recheck_queued_fire`) for DS-R4 rather than a second copy.
  It returns early unless the source is `Trigger` (`gateway.rs:1038`), and `to_caller` treats
  only `Trigger` copies as grant holders (`inbox.rs:166-170`); the copies here are `Delegate` or
  `Report`, so detect the grant by the copy's `key_id` (the grant id the gateway stores as
  `key_id`, `gateway.rs:782`) naming a grant row of that owner held by `broker:<id>`, whose
  broker the gate checks. Not by `credential_id`: the child copy clears it
  (`delegation.rs:717`), and keeping it would put children under the one-queued-fire-per-credential
  index and the revoke-time discard of queued fires.
- `design/primary-agent.md` is left as written; `design/daily-start.md` records the deviation.
- Two scenarios only; the revoked, expired and deactivated cases are unit tests, to keep CI small.
- Known limit: a one-off schedule's grant is revoked at its fire, so its queued children and report are not started/undelivered (DS-R5). Owner decision 3 (2026-12-03): repeating schedules only for now; one-off hand-off is a follow-up.

## Owner decisions (Roshan, 2026-12-03)

1. A disabled schedule broker also stops waiting children and report turns. **Decided:** yes, the
   same gate as a waiting schedule fire (DS-R4, DS-R5).
2. Proof. **Decided:** two new scenarios; the revoked, expired, deleted, broker-disabled and
   deactivated cases are unit tests, to keep CI small.
3. One-off schedules. **Decided:** repeating schedules only for now; a one-off schedule's hand-off
   ends `not_started` because its grant is revoked at its fire. Keeping it alive is a follow-up.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-03 | DS-R4 | A | Roshan | DS1 W1 | Build note: a grant copy is found by its `key_id` naming a grant row of the owner held by `broker:<id>`, not by `credential_id`, which the child copy clears (`delegation.rs:717`); the line ref `inbox.rs:162-166` is `166-170`. A grant copy reads the live user row: a missing or deactivated person starts nothing, never the stored role. A store error during the re-check is returned as an error, so a report retries on the next sweep and a queued child fails closed (`not_started`). No behaviour beyond DS-R4 and DS-R5. |
| 2026-12-03 | DS-R4 | A | Roshan | DS1 W1 | Wording names the two other callers `to_caller` covers: the immediate child start (`delegation.rs:1564`) and the report start (`delegation/report.rs:999`). No behaviour change. |
| 2026-12-03 | DS-R1, DS-R4, DS-R6 | A | Roshan | DS1 W1 | Scenario setup: both scenarios make a daily (cron) schedule and fire it with `schedule_run_now` in the same turn, instead of a one-off ten seconds ahead, because the schedule broker revokes a one-off grant when its fire is accepted and the DS-R4 re-check then refuses the child. A run-now fire goes through the same gateway fire (`runs.source` `broker:vam.schedule`). Only `when` steps, mocks and the world piece changed; no `then`, no behaviour change. |
| 2026-12-03 | DS-R5 | A | Roshan | DS1 close | Known limit recorded: a one-off schedule's grant is revoked when its fire is accepted, so a hand-off from a one-off run ends `not_started` and its report undelivered (DS-R5 as written). Owner chose repeating schedules only for now (decision card 2026-12-03); keeping a spent one-off grant alive for its own children is a later, class B change. |
