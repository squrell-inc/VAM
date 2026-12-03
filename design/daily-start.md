# Daily start and Monday brief

Status: **approved by the owner 2026-12-03.** Read against VAM `feat/primary-agent` at
`48eb731` (release PR #297 open) and vam-marketplace `main` at `5126b51` plus PR 25.
Lane branch: `feat/daily-start` (VAM and vam-marketplace), cut from `main` after the
primary-agent release. Builds on `design/primary-agent.md`.

## 1. What it solves

People start their day piecing their work together from their ticket tracker, the sprint,
the calendar and mail; heads have no single Monday view of their team. A schedule wakes the
person's assistant, the assistant hands read-only jobs to two specialist agents with
`delegate_run`, and writes one brief from their reports.

Today a scheduled run cannot hand work off (`delegation.rs` source check, PA-R204). The owner
approved (2026-12-03) changing that for schedule-started runs only.

## 2. How it works

```mermaid
flowchart TB
  S1["Person: set up my daily start"] --> S2["Assistant loads routines skill, fills schedule_create"]
  S2 --> S3{"Person approves the schedule once"}
  S3 -- "allow" --> F["Weekday fire: assistant run, runs.source = broker:vam.schedule"]
  F --> C1{"delegate_run source check"}
  C1 -- "exactly broker:vam.schedule (new)" --> P{"Assistant policy for delegate_run"}
  C1 -- "child, report, other trigger, shared App" --> X1["Refused as today"]
  P -- "ask" --> T{"Person taps Allow"}
  P -- "allow" --> K
  T -- "allow" --> K["Two children start as the person"]
  T -- "deny or no tap" --> X2["No hand-off, no brief"]
  K --> Q["Queued if the child Space is busy (re-checked as the person)"]
  K --> R["Children read only, then end"]
  Q --> R
  R --> RT["Report turn on the routine thread (re-checked as the person)"]
  RT --> BR["Assistant writes the brief"]
```

```mermaid
sequenceDiagram
  participant SB as Schedule broker
  participant V as vamd
  participant PA as Assistant run
  participant App as App
  participant C as Child agents
  SB->>V: fire (grant, onBusy SKIP)
  V->>PA: start run, source broker:vam.schedule
  PA->>V: delegate_run x2 (read-only requests)
  V->>App: approval.pending (policy ask)
  App->>V: Allow
  V->>C: child runs as the person (source delegate:parent)
  PA->>V: task_complete ("your brief is on its way")
  C-->>V: end with replies
  V->>PA: report turn (source report:child)
  PA->>App: brief in the routine thread
```

## 3. Issues found and how they are resolved

1. **Later starts would lose the person's permissions.** The child and report copy the
   scheduled run's caller, whose key is the schedule's grant (`gateway.rs` trigger caller,
   `delegation.rs` caller copy). A queued child (`api/queue.rs`) and every report turn
   (`delegation/report.rs`) re-check that copy with `QueuedCaller::to_caller`, which reads the
   grant as an API key: explicit scope mode, only `runs:start`, which no member role holds, so
   the effective scopes are empty. **Resolution (owner, 2026-12-03):** when the copied key is a
   schedule grant, re-check it as a grant: not revoked, person active, scopes from the person's
   current role (as at the fire). A deleted schedule or deactivated person stops queued children
   and undelivered reports, the same rule as a revoked key (owner decision 14).
2. **`run.finished` arrives before the brief.** The scheduled run ends right after the hand-off
   and notifies; report turns do not (decision 12). **Resolution:** no code; the routines skill
   ends the scheduled run with "your brief is on its way".
3. **Squrell PA 1.0.0 was never released** (vam-marketplace PR 25 held). **Resolution:** PR 25
   stays 1.0.0; the lane adds 1.1.0 on top; both merge and tag together at rollout.

## 4. Data

No new table, column or field. Uses `runs.source` (`broker:vam.schedule`,
`delegate:<parentRunId>`, `report:<childRunId>`), `delegations.caller_json` (copy holding the
grant id, read by the fix) and `threads.origin_kind` (`schedule`, `sub_agent`).

## 5. Interfaces

- **Routes:** none added or changed.
- **`delegate_run`:** inputs and outputs unchanged. Only the source check changes: a run whose
  source is exactly `broker:vam.schedule` passes; every other sourced run still gets
  `delegate_not_from_person:` ("only a run a person or their schedule started may hand a job to
  another agent").
- **Squrell PA 1.1.0 tools:** `builtin:load_skill` allow; `builtin:delegate_run` ask;
  `builtin:schedule_list`, `schedule_get` allow; `schedule_create`, `schedule_update`,
  `schedule_delete` ask.
- **Skill `squrell-routines` 1.0.0** (instructions only, `tools: []`): setup (cron
  `30 9 * * 1-5` daily start or `0 9 * * 1` Monday brief, `Asia/Kolkata`, workspace SAME, thread
  NEW named after the routine, onBusy SKIP, default expiry); at the fire, two `delegate_run`
  calls with fixed read-only requests (tickets and sprint; meetings and mail), a new child thread
  each day; in the report turn, a four-part brief (focus, blockers, meetings, mail to answer)
  naming what did not come back; never call schedule tools inside a scheduled run.

## 6. Permissions and safety

- Exact match on the schedule broker source; other triggers, children, report turns and shared
  App runs stay refused. PA-R218 loop guard unchanged.
- The schedule approval covers the fire only; each hand-off follows the assistant's own policy.
- Children run as the person, only to agents the person may use, depth one, at most 4 per task,
  under each child's own policy. Receipts carry schedule grant, assistant run, child.

## 7. Failure paths

| Case | Result |
| --- | --- |
| No tap or Deny | Nothing handed off; no brief; next fire skipped only if still busy (SKIP). |
| Child Space busy | Queued up to 24 h, then `not_started`; the brief names the missing part. |
| Connector sign-in expired in a child | Report shows it; brief asks the person to reconnect. |
| vamd restart | Sweeper delivers pending reports (PA-R225); a missed fire runs once late (LATEST). |
| Schedule deleted | No more fires; queued children and undelivered reports stop (Issue 1). |
| Agent access removed | `agent_access_required:` at the call, `not_started` if queued. |
| Routine Space or thread deleted | Fire denied; due reports undeliverable (PA-R230). |
| Person deactivated | Fire denied; queued children and reports do not start. |

## 8. Changes to existing designs

| Item | Effect |
| --- | --- |
| Locked decision 2 / PA-R204 | Deviates, approved by the owner 2026-12-03 |
| Owner decision 14 (caller re-check) | Extends: a schedule grant is re-checked as a grant (approved 2026-12-03) |
| PA-R218, decision 12, schedule broker, delegation flow | Builds on, unchanged |
| Squrell PA listing | Extends to 1.1.0 |

## 9. Phases

1. **DS1 Scheduled hand-off** (VAM): schedule-started runs may call `delegate_run`; queued
   children and reports keep the person's permissions; PA-R204 amended; two scenarios. S.
   Depends on the primary-agent release on `main`.
2. **DS2 Routines** (vam-marketplace): Squrell PA 1.1.0 with schedule tools and the
   `squrell-routines` skill; spec at `spec/features/daily-start/2-routines.md` there. S. Builds
   alongside DS1.
3. **DS3 Pilot rollout**: deploy vamd with DS1, merge and tag PR 25 and DS2, setup note,
   test with one engineer and one head. S. Depends on DS1, DS2. Checklist, not a spec.

## 10. Decisions (2026-12-03)

Q1 re-check schedule grants as grants: yes. Q2 no "brief ready" notification in the pilot.
Q3 new child thread each day. Q4 PR 25 stays 1.0.0, 1.1.0 on top. Q5 DS2 spec in
vam-marketplace. Q6 missed fire runs once late (LATEST).
