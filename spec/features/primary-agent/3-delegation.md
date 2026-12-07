---
feature: primary-agent
code: PA
lane: feat/primary-agent
phase: PA3
title: Delegation and report back
status: shipped
shipped_at: 2026-12-03  # release PR feat/primary-agent into main
approved_by: Roshan
approved_at: 2026-12-02  # PR #274, all 15 recommendations taken
design: design/primary-agent.md (sections 2, 3, 4, 5, 6, 7, 8 row PA3, 9)
tracker: .cursor/workstreams/primary-agent.md (PA3 section made at /build)
new_routes: []
changed_routes:
  - GET /v1/spaces/{id}                                   # threads[].origin can be sub_agent, with from* and startedBy
  - GET /v1/workspaces/{id}/threads/{thread}              # children[] is now filled
  - GET /v1/workspaces/{id}/threads/{thread}/messages     # author your_agent; task_start source delegate and report
locked_decisions_relied_on:
  - No per-agent permission targets; each agent's own policies apply (locked 3, design section 9 decision 1).
  - Cards are Jig cards; no new UI protocol (locked 4, design decision 2).
  - Delegations per task default 4, VAMD_MAX_DELEGATIONS_PER_TASK; 24-hour queue limit (locked 5, design decision 3).
  - Agent access Hidden / Visible / Usable; Hidden answers like a missing URN (locked 6).
  - Visible but not usable is `agent_access_required:`, not the design's `agent_not_usable` (locked 7).
  - Default Space per agent is today's `default_space` row (locked 8).
  - The Squrell PA listing ships `builtin:delegate_run: ask` (locked 16, PA1 PA-R31); PA3 makes it live.
  - Thread log v1 stays v1; `task_start.source` is additive (locked 17).
  - All new response fields are additive; no route is added or removed (locked 20).
  - Work outside chat decision 6 reads as "any run a person did not start" (locked 21, design section 7).
---

# PA3: Delegation and report back

Notes: PA3 builds after the fix-card lane (VAM #259) reaches the lane; Jig paths are `origin/main`'s
(`spec/jig/builtins/`, `vam-spec/src/jig.rs:29-35`). Line numbers are the lane's unless marked
`main`. Refusal codes are typed tool-error prefixes, as in `grants.rs:132`. The Squrell PA listing
(PA1) carries the `builtin:delegate_run: ask` rule this phase reads.

## Intent

The assistant can hand a job to another agent the person may use, with the person's approval.
The job runs as that person in the other agent's Space, in a new thread linked back, and its
result comes back into the asking thread exactly once, labelled as the other agent's words.

## Out of scope

- Any Squrell App screen: badge, "Started from here", author labels, card rendering (PA4).
- Part 2 (`origin.kind = request`, `author.kind = person`), background agents, per-agent
  permission targets (`agent:<urn>`, `agents:*`) and any `vam.delegate` broker.
- Notifications: no producer for the reserved `report.arrived`, `delegation.*` (`notifications.rs:54-56`).
- Delegation more than one level deep, and new routes, proto messages or Jig actions.

## Requirements

**PA-R201** WHEN a session starts for an agent whose policy names exactly `builtin:delegate_run`
(owner decision 3), whatever the run's source, THE SYSTEM SHALL offer the host tool `delegate_run`
with `agentUrn` (required; any URN, with a hint list of at most 5 recently used agents the person
may use, the run's own left out; amended by memory M2 and D2), `title`
(1 to 80 chars), `message` (up to 32 KiB) and optional `threadId`.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::agent_list_leaves_out_the_caller_and_stops_at_max_agents)
Contract: `delegate_run` input schema (beside `notifications_list_tool_spec`, `crates/vam-runtime/src/skills.rs:529`)
Status: met

**PA-R202** WHEN the assistant calls `delegate_run` THE SYSTEM SHALL decide it as side effect
`MutableExternal` on target `builtin:delegate_run` under the assistant's own policy, so it asks
first by default on the existing approval card showing the agent, title and exact message.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back
Status: met

**PA-R203** WHEN the person denies the approval THE SYSTEM SHALL refuse at the call and record no
thread, run, delegations row, card or report, as for every refusal in PA-R204 to PA-R209.
Proves: a-denied-delegation-starts-nothing, an-assistant-cannot-delegate-to-itself
Status: met

**PA-R204** WHEN `delegate_run` runs in a run whose `runs.source` is not NULL (child, report turn,
schedule, any trigger) THE SYSTEM SHALL refuse it with `delegate_not_from_person:`.
Proves: a-delegated-agent-cannot-delegate-again; Unproven (unit test: vam-orchestrator::delegation::refused_in_schedule_and_report_runs)
Status: met

**PA-R205** WHEN `agentUrn` is the asking run's own agent, or the child would run in the asking
Space THE SYSTEM SHALL refuse with `delegate_self:`.
Proves: an-assistant-cannot-delegate-to-itself
Status: met

**PA-R206** WHEN `agentUrn` is hidden from the person or missing THE SYSTEM SHALL answer with the
missing-agent text, equal for both (`agent_access.rs:280-291`).
Proves: a-delegation-to-an-agent-the-member-may-not-use-is-refused
Status: met

**PA-R207** WHEN `agentUrn` is visible to the person but not usable THE SYSTEM SHALL refuse with
`agent_access_required:` (locked 7).
Proves: a-delegation-to-an-agent-the-member-may-not-use-is-refused
Status: met

**PA-R208** WHEN a task already has as many delegations rows as `VAMD_MAX_DELEGATIONS_PER_TASK`
(a positive integer, default 4; owner decision 6) THE SYSTEM SHALL refuse with `delegate_limit:`.
Proves: a-fifth-delegation-in-one-task-is-refused; Unproven (unit test: vam-orchestrator::delegation::limit_reads_the_env_override)
Status: met

**PA-R209** WHEN `title` or `message` is empty or over its limit, or `threadId` is not an earlier
child thread of `agentUrn` owned by the person THE SYSTEM SHALL refuse with a typed tool error.
Proves: Unproven (unit test: vam-orchestrator::delegation::arguments_are_checked)
Status: met

**PA-R210** WHEN the checks pass THE SYSTEM SHALL start the child as the asking run's owner in the
target's default Space for that person (`spaces.rs:449`), or the named thread's Space, in a new
thread labelled `title` (or the named thread), with `message` as its user message, whose
`author` reads `{kind: your_agent, agentUrn, label}` naming the assistant (owner decision 7).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back, a-delegation-continues-an-earlier-child-thread; Unproven (unit test: vam-orchestrator::delegation::report_and_child_messages_read_as_your_agent)
Status: met

**PA-R211** WHEN vamd makes the child thread row THE SYSTEM SHALL write `origin_kind = sub_agent`,
the asking run's Space, thread and run ids, and `started_by_agent_urn` (the assistant).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::child_is_recorded_before_the_tool_answers)
Status: met

**PA-R212** WHEN the owner reads a child thread or its Space THE SYSTEM SHALL show `origin` with
`kind: sub_agent`, `fromSpaceId`, `fromThreadId`, `fromRunId` and `startedBy {agentUrn, label}`.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::space_read_and_thread_read_show_the_sub_agent_origin)
Contract: GET /v1/spaces/{id} and GET /v1/workspaces/{id}/threads/{thread}, `origin` (ThreadOrigin)
Status: met

**PA-R213** WHEN the child is started or queued THE SYSTEM SHALL record its thread, run and
`delegations` rows (design section 3, key `child_run_id`) before the tool answers `{childRunId,
agent {urn, label}, spaceId, threadId, state: started | queued, note}` (the note says end the turn),
so the child still runs and reports if the asking VM dies (design section 6).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::child_runs_and_reports_after_the_asking_run_dies)
Status: met

**PA-R214** WHEN the child runs THE SYSTEM SHALL apply only the target agent's own spec,
permissions, policies, model and budget, never carry the assistant's allow into it, and put the
child's approvals to the person in the child's thread.
Proves: a-delegated-agent-asks-the-member-in-its-own-thread
Status: met

**PA-R215** WHEN the target Space has a live task THE SYSTEM SHALL queue the child as a whole run,
never steer it into the live task, and start it when the Space frees.
Proves: a-delegation-to-a-busy-space-waits-its-turn
Status: met

**PA-R216** WHEN a queued child is still waiting 24 hours after it was queued THE SYSTEM SHALL
never start it and record it as `not_started`.
Proves: Unproven (unit test: vam-orchestrator::delegation::queued_child_expires_after_24h)
Status: met

**PA-R217** WHEN a queued child comes to start and its Space is gone or the person may no longer
use the agent THE SYSTEM SHALL not start it and record it as `not_started`.
Proves: a-queued-delegation-whose-access-is-removed-reports-not-started; Unproven (unit test: vam-orchestrator::delegation::a_queued_child_whose_space_is_gone_is_not_started, vam-orchestrator::delegation::a_queued_child_is_not_started_when_access_is_removed_the_key_revoked_or_the_user_deactivated)
Status: met

**PA-R218** WHEN any run whose `runs.source` is not NULL calls a loop-guarded tool (such as
`schedule_create`) THE SYSTEM SHALL refuse it with the loop guard message (today `grants.rs:249`
refuses only `broker:` sources; owner decision 2).
Proves: Unproven (unit test: vam-orchestrator::grants::loop_guard_refuses_delegate_and_report_runs); scheduled-message-runs-at-its-time (existing, stays green)
Status: met

**PA-R219** WHEN vamd starts a child or a report THE SYSTEM SHALL write `runs.source`
`delegate:<parentRunId>` or `report:<childRunId>` (`api/run_start.rs:44-49`; owner decision 1).
Proves: Unproven (unit test: vam-orchestrator::delegation::run_source_of_child_and_report)
Status: met

**PA-R220** WHEN a child's or a report's task starts THE SYSTEM SHALL write `task_start` `source`
`{kind: delegate, parentRunId, byAgent}` or `{kind: report, childRunId, agentUrn, outcome,
receiptDigest}` (`grants.rs:151`, `thread_recorder.rs:742`).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].detail.source` on `task_start`
Status: met

**PA-R221** WHEN the owner reads the asking thread THE SYSTEM SHALL fill `children` (always `[]`
today, `api/threads.rs:525-526`) with one entry per delegations row of that thread, oldest first,
each `{spaceId, threadId, label, agentUrn, agentLabel, state}` with `state` `queued`, `running`,
`waiting` (paused on a person), `done`, `failed` or `not_started`.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back, a-delegation-to-a-busy-space-waits-its-turn; a-fifth-delegation-in-one-task-is-refused, a-delegated-agent-asks-the-member-in-its-own-thread (children read); Unproven (unit test: vam-orchestrator::delegation::children_read_oldest_first_with_waiting_derived)
Contract: GET /v1/workspaces/{id}/threads/{thread}, `children` (ThreadChild)
Status: met

**PA-R222** WHEN PA3 ships THE SYSTEM SHALL add the built-in Jig `vam.delegation` as
`spec/jig/builtins/delegation.json` (data: agent, title, state, spaceId, threadId, `card_id`),
using only closed-catalog primitives, with no action and an empty result (owner decisions 10, 11).
Proves: Unproven (unit test: vam-spec::jig::delegation_builtin_is_display_only)
Status: met

**PA-R223** WHEN a delegation starts or queues, and at each later state change, THE SYSTEM SHALL
emit the `vam.delegation` card in the asking thread with `card_id` the child run id, updated in place.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::the_card_follows_each_state_on_the_asking_run_even_after_it_ended)
Status: met

**PA-R224** WHEN a child ends in any state, or is recorded `not_started`, THE SYSTEM SHALL queue a
single report task on the parent thread, as the same person and the parent Space's agent, and set
`reported_at` with it, so each `child_run_id` reports exactly once.
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::failed_child_reports_failed)
Status: met

**PA-R225** WHEN vamd starts, and on each receipt sweep (`bin/vamd.rs:638`, `:1023`), THE SYSTEM
SHALL queue the report of every ended or `not_started` delegation with no `reported_at`.
Proves: Unproven (unit test: vam-orchestrator::delegation::sweeper_reports_after_restart_once)
Status: met

**PA-R226** WHEN the report task starts THE SYSTEM SHALL give it the user message `<vam:report
agent outcome run receipt>` with the asked title, the child's approval counts and its final reply
(capped at 8 KiB with a cut note, labelled "not checked by VAM", fence text inside neutralised).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back; Unproven (unit test: vam-orchestrator::delegation::report_is_fenced_and_capped)
Status: met

**PA-R227** WHEN the owner reads the parent thread's messages THE SYSTEM SHALL give the report's
user message `author: {kind: your_agent, agentUrn, label}` naming the child agent, in both views
(today every user message reads `you`, `api/threads.rs:188`).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].author` (MessageAuthor)
Status: met

**PA-R228** WHEN the parent Space is busy as reports arrive THE SYSTEM SHALL queue them, never
steer, and join all reports waiting on that thread into one task (owner decision 8).
Proves: waiting-reports-survive-a-stop-and-arrive-as-one-task
Status: met

**PA-R229** WHEN the person stops a run in the parent Space THE SYSTEM SHALL keep every queued
report task while discarding their queued messages as today (`api/stop.rs:141-160`).
Proves: waiting-reports-survive-a-stop-and-arrive-as-one-task
Status: met

**PA-R230** WHEN a report cannot be delivered (parent Space deleted, or the assistant no longer
usable by the person) THE SYSTEM SHALL start no report task, mark the delegation reported, and
append the outbox event `vam.v1.delegation.report_undelivered` (host ids only) on the child run.
Proves: Unproven (unit test: vam-orchestrator::delegation::undelivered_report_is_an_outbox_event)
Status: met

**PA-R231** WHEN receipts are issued THE SYSTEM SHALL add host-tier fields as `requestTrigger` is
(`receipt.rs:905-917`): the asking run's `delegations [{childRunId, agentUrn, threadId, state,
requestDigest}]`, the child's requesting run and agent, and the report run's child receipt
digests; digests only, never text (owner decision 9).
Proves: the-assistant-hands-work-to-another-agent-and-reports-back
Status: met

**PA-R232** WHEN PA3 ships THE SYSTEM SHALL document in `docs/api/openapi.yaml` (`:3921-3926`) the
filled `children`, the report's `author.kind: your_agent` and source kinds `delegate` and `report`
(`ThreadChild`, `MessageAuthor` already hold the enums), and regenerate the TypeScript SDK types.
Proves: Unproven (no CI check compares responses with openapi.yaml; `npm run check:gen` keeps the SDK in step)
Contract: docs/api/openapi.yaml, the three changed routes
Status: met

## Scenarios to add (pending)

- `the-assistant-hands-work-to-another-agent-and-reports-back`: given a member, an assistant with
  `builtin:delegate_run: ask` and a second agent; when the member approves the card and the child
  succeeds; then the child thread reads `origin.kind: sub_agent` with `startedBy` and a `delegate`
  task source, `children` shows it `done`, the `vam.delegation` card (`card_id` = child run id)
  ends at `done`, a report task with source kind `report` holds the fence and reads
  `author.kind: your_agent`, and the three receipts carry the delegation fields.
- `a-denied-delegation-starts-nothing`: deny the card; `children` empty, no new child thread.
- `a-delegated-agent-cannot-delegate-again`: a second agent whose policy also names the tool
  calls it in its child run and gets `delegate_not_from_person`.
- `an-assistant-cannot-delegate-to-itself`: naming its own agent gets `delegate_self`.
- `a-delegation-to-an-agent-the-member-may-not-use-is-refused`: a hidden agent answers like a
  missing one; an `(org, approval)` agent gets `agent_access_required`.
- `a-fifth-delegation-in-one-task-is-refused`: five allowed calls in one task; four start, the
  fifth gets `delegate_limit`.
- `a-delegated-agent-asks-the-member-in-its-own-thread`: the child's guarded tool waits in the
  child thread; `children` shows `waiting`, then `done` after approval.
- `a-delegation-to-a-busy-space-waits-its-turn`: target Space busy; the tool answers `queued`,
  `children` shows `queued`, the child runs after the live task.
- `a-queued-delegation-whose-access-is-removed-reports-not-started`: access removed before the
  queued child starts; it never starts, `children` shows `not_started`, one `not_started` report.
- `waiting-reports-survive-a-stop-and-arrive-as-one-task`: two children end while the parent
  Space is busy and the member stops the live run; one report task holds both reports.
- `a-delegation-continues-an-earlier-child-thread`: passing an earlier child's `threadId` runs
  the child in that thread; no thread is made.

## Owner decisions (Roshan, 2026-12-02)

All fifteen recommendations were taken ("go with recommendations").

1. `runs.source` format: design `delegate:<parentRunId>` vs code `broker:vam.delegate` (`notifications.rs:25`, `:1115`). **Decided:** the design's; drop the constant, match the prefix.
2. Loop guard width (`grants.rs:249`, main `:204`, `broker:` only). **Decided:** any non-NULL source, report turns included (design section 7).
3. Which agents get the tool. **Decided:** only agents whose policy names exactly `builtin:delegate_run` (allow or ask), whatever the run source, as `notifications_list` opts in (`notifications_tool.rs:21`).
4. Access refusal code. **Decided:** `agent_access_required:` (locked 7), not `agent_not_usable`.
5. Bad `threadId` (foreign, missing, other agent's). **Decided:** the missing-thread text; no new code.
6. Invalid `VAMD_MAX_DELEGATIONS_PER_TASK` (0, negative, non-numeric). **Decided:** reads as 4, with a warning at start.
7. Author of the child thread's first message (PA2 kept `your_agent` for reports). **Decided:** `your_agent` naming the assistant.
8. Joined report shape. **Decided:** one message, one fence per child in end order; both sources name the oldest child; `author` names the agent if one, else lists them with no `agentUrn`.
9. Receipt field names. **Decided:** `delegations[]`; child `requestDelegate {parentRunId, agentUrn}`; report `requestReports [{childRunId, receiptDigest}]`; `requestDigest` = sha256 of `message`.
10. Keep `vam.delegation` out of `SHOW_JIGS` (main `vam-spec/src/outbox.rs:62`). **Decided:** yes, host-only, so a guest cannot show it.
11. "Open link" on the card (no link primitive or navigate action in the catalog). **Decided:** data carries `spaceId`, `threadId`; PA4 decides the tap.
12. Notifications on child and report ends. **Decided:** no `run.finished` for either; child approvals notify as today.
13. Shared App runs. **Decided:** refuse with `delegate_not_from_person` (compare `grants.rs:269`).
14. Who a queued child runs as. **Decided:** a copy of the asking run's caller, re-checked at start like a queued message (`inbox.rs:152-192`); revoked key or deactivated user reads `not_started`.
15. Outcome values. **Decided:** `succeeded`, `failed`, `not_started`, with a short host reason (stopped, timed out, expired, no access, Space gone).

## Build notes (decided by the plan, no behaviour change)

- Agent list: a host-written run input like `attached_playbooks` (`playbook_activation.rs:20`),
  most recently used first; a hint only, the checks decide. Checks run after Allow (design flow).
- Default Space: `released`, `draft` only if the person sees only their own draft (PA1). The child
  thread keeps a `created_via` from today's set (`spaces.rs:270`).
- No receipt (no node keys): wait 60 s as `run.finished` does (`receipt.rs:1216`), then report
  without a digest. Report cap: `cap_output_noted` (`host_tools.rs:240`).
- Card updates: `outbox.card`, `source: host`, on the asking run (`outbox.rs:438`, `:567`), also
  after it ends, outside the guest rate. Queue as a triggered fire (`api/inbox.rs:494`), expiry by
  `not_after` (`api/queue.rs:59-65`), start-time access check `api/inbox.rs:615`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-02 | PA-R219 | B | Roshan | #274 | `runs.source` is the design's `delegate:<parentRunId>`; the code's `broker:vam.delegate` constant is dropped (decision 1). |
| 2026-12-02 | PA-R204, PA-R218 | B | Roshan | #274 | Loop guard covers any run whose `runs.source` is not NULL, report turns included (decision 2). |
| 2026-12-02 | PA-R201 | B | Roshan | #274 | Tool offered only to agents whose policy names `builtin:delegate_run` (decision 3). |
| 2026-12-02 | PA-R207 | B | Roshan | #274 | Refusal prefix `agent_access_required:` replaces the design's `agent_not_usable` (decision 4, locked 7). |
| 2026-12-02 | PA-R208, PA-R209 | B | Roshan | #274 | Invalid limit reads as 4 with a warning; bad `threadId` uses the missing-thread text (decisions 5, 6). |
| 2026-12-02 | PA-R210, PA-R224, PA-R228, PA-R231 | B | Roshan | #274 | Child first message author `your_agent` (assistant); joined report shape; receipt field names; outcome values (decisions 7, 8, 9, 15). |
| 2026-12-02 | PA-R222, PA-R223 | B | Roshan | #274 | `vam.delegation` host-only (not in `SHOW_JIGS`); card carries `spaceId`/`threadId`, PA4 decides the tap (decisions 10, 11). |
| 2026-12-02 | PA-R204, PA-R217 | B | Roshan | #274 | No `run.finished` for child or report runs; shared App runs refused; queued child re-checked as the asking caller (decisions 12, 13, 14). |
| 2026-12-02 | PA-R217 | A | plan (class A) | W5 | Proves line names the W5 unit tests for the Space-gone case (no delete route) and the access, revoked-key and deactivated-user cases; Status stays `pending` until D9 is green (W6). |
| 2026-12-02 | PA-R211, PA-R212 | A | plan (class A) | W3 | Proves lines name the W3 unit tests that show the origin columns and the origin JSON on both reads; no behaviour change. |
| 2026-12-02 | PA-R210 | A | plan (class A) | W6 | Text names the child's message author `your_agent` (the assistant), decided as owner decision 7 and filed under R210 in #274; Proves adds the W6 unit test. No behaviour beyond the decision. |
| 2026-12-03 | PA-R213, PA-R217 | B | Roshan (card) | close | Scenario a-queued-delegation-whose-access-is-removed-reports-not-started then.6: `runs count 1` became `wait-run` on the target plus `runs count 2, latest FAILED, no session`, because the never-started child is a recorded run (R213). No behaviour change. |
| 2026-12-03 | PA-R224 | B | Roshan (card) | close | Scenario the-assistant-hands-work-to-another-agent-and-reports-back then.5 matches the one `report` task_start on the asking thread (`any: true, max: 1`), because that thread also holds the person's task starts (R224). No behaviour change. |
| 2026-12-03 | PA-R231 | A | plan (class A) | W8 | `requestDelegate.agentUrn` names the asking run's agent, as decision 9 and "the child's requesting run and agent" read. |
| 2026-12-03 | PA-R204 | B | Roshan | DS1 W1 | Amended by daily-start DS1 (DS-R1, DS-R2): a run whose `runs.source` is exactly `broker:vam.schedule`, and which is not a shared App's run, may call `delegate_run`; every other sourced run and every shared App run is still refused, with the text "only a run a person or their schedule started may hand a job to another agent". Its child and report copies are re-checked as a grant (DS-R4). See `spec/features/daily-start/1-scheduled-hand-off.md`. |
| 2026-12-07 | PA-R201 | B | Roshan | design | Amended by memory M2 (MD-R12, MD-R13): `agentUrn` has no `enum`; any URN is accepted and PA-R205 to PA-R207 decide. The at most 20 agents become a hint list in the description, which also says "find others with memory" (scope Q3, Roshan 2026-12-07). |
| 2026-12-07 | PA-R201 | B | Roshan | D2 | The hint list holds at most 5 agents (`delegation::MAX_AGENTS`), was 20 (memory D2, approved by Roshan 2026-12-07 16:39Z: "lets go with your recommendation before release"). |
