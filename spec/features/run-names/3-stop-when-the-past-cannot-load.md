---
feature: run-names
code: RN
lane: run-names (branch fix/run-names)
phase: RN3
title: Stop when the thread's past can't be loaded
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card, option "Approve with the gate fix")
approved_at: 2026-12-24
design: design/run-names.md (section 8 last row, section 9 row RN3, section 10 answer 2)
tracker: .cursor/workstreams/run-names.md
new_routes: []
changed_routes: []
proto_changes: []
locked_decisions_relied_on:
  - When a thread's past can't be loaded, the run stops before it starts and asks to retry (design section 10, answer 2).
  - The thread log is append-only. Nothing is rewritten or deleted.
  - The guest gets its past only by a digest vamd wrote and granted to that run (AR-2.4, AR-2.5).
---

# RN3: Stop when the thread's past can't be loaded

Notes: read against the lane tip `22ecefe` (VAM `main` at `51058d0` plus the design). Paths are under
`crates/vam-orchestrator/src/`. RN1 uses the ids up to RN-R49 on the same branch, so this phase starts at RN-R51.
The marks **[P1]** to **[P3]** are choices the owner made with this spec, listed in "Changes to approved requirements and design".

## Intent

When vamd can't hand a thread's past to a new run, the run carries on with only the new message, and the first
model request then hides the whole earlier conversation from every later run. After this phase the run stops
before the agent starts, says so in plain words, and hides nothing. The next message gets the full past.

Reading the code for this spec showed a second way to the same loss, with no error at all: a run that waited at a
playbook gate is resumed without its past every time. RN-R60 covers it.

## Out of scope

- A Retry button in Squrell App. The app already shows a failed run's `error` text; the person sends the message again.
- Retrying automatically, or keeping an approval open so that it can be given again.
- A new run on a log that is damaged part of the way (`Integrity::BrokenAt`). It still starts from what is before the
  damage, with the `vam.v1.thread.log_warning` event when something is, as today.
- A crash resume that has model work to pick up, or whose log can't be read or is damaged. It already stops, with its
  own text and `reason: resume_unavailable`.
- Images that are missing from the past, and web addresses that can't be inherited: a note or a log line, as today.
- Threads whose past was already hidden before this change.

## Allowed routes

None. No route, proto field, table or event type is added. A failed run's stored result (`error`, `reason`) gets two
new texts and one new `reason` value.

## How it is built

| Piece | Today | After |
|---|---|---|
| `api/mod.rs`, `apply_thread_start` | A context that can't be staged is logged and the plain prompt is returned | Returns an error |
| `api/mod.rs`, `run_lifecycle` | Stops when `prepare_thread_context` fails, with the raw error as the text | Stops for both failures, before `record_task_start`, with the RN-R52 result |
| `api/mod.rs`, `attach_log_resume_context` | Logs a failed read, build or stage and resumes without the context | Returns an error; the caller ends the run |
| `api/mod.rs`, a gate resume | `attach_log_resume_context` returns early: a gate decision names no approved tool | Builds the context from the log as a new run does, and stages it |
| `api/resume_run.rs`, the `NothingDecided` branch | Calls `apply_thread_start` and goes on | Ends the run when it or the prepare fails |

## Requirements

"The past can't be loaded" means that preparing the thread, reading its log, building its context, writing the
context beside the session, or granting it to the run failed.

**RN-R51** WHEN a run starts, whoever or whatever started it, and its thread's past can't be loaded THE SYSTEM SHALL
end the run `FAILED` before it hands the task to the guest and before it writes `task_start`, so that no model
request is made.
Proves: a-run-stops-when-its-past-cannot-be-loaded; Unproven for a failed prepare, read or build (unit test:
api::thread_start_tests::a_failed_prepare_ends_the_run_with_the_load_result)
Status: met

**RN-R52** WHEN a run ends under RN-R51, RN-R56 or RN-R58 THE SYSTEM SHALL store the result `error` as exactly "Could not load
this conversation. Nothing was lost, please try again." with `reason: thread_context_unavailable`, except where
RN-R55 applies.
Proves: a-run-stops-when-its-past-cannot-be-loaded, an-approved-action-does-not-run-when-the-past-cannot-be-loaded
Status: met

**RN-R53** WHEN a run ends under RN-R51, RN-R56 or RN-R58 THE SYSTEM SHALL append the existing event
`vam.v1.thread.context_unavailable` once with the technical cause in `error`, log that cause on the node, and not
put it in the run's result.
Proves: a-run-stops-when-its-past-cannot-be-loaded; Unproven for "once" and "not in the result" (unit
test: api::thread_start_tests::a_failed_load_is_one_event_and_keeps_the_cause_out_of_the_result)
Status: met

**RN-R54** WHEN a run ended under RN-R51, RN-R56 or RN-R58 and a later message in the same thread finds the past
loadable THE SYSTEM SHALL give that run the whole conversation as it was before the failure; ending the failed run
SHALL add no message, rollback or compaction record to the log.
Proves: a-run-stops-when-its-past-cannot-be-loaded, an-approved-action-does-not-run-when-the-past-cannot-be-loaded
Status: met

**RN-R55** **[P1]** WHEN the past can't be loaded because it is over the context size guard
(`ContextError::TooLarge`) THE SYSTEM SHALL end the run under RN-R51, RN-R56 or RN-R58 with `error` exactly "This conversation is too
long to continue. Nothing was lost, please start a new thread." and the same `reason`.
Proves: Unproven (unit test: api::thread_start_tests::a_past_over_the_size_guard_asks_for_a_new_thread; 16 MiB of history is too
slow for a scenario)
Status: met

**RN-R56** **[P2]** WHEN a run parked for an approval, a question or a gate is resumed by any decision and its past can't be
loaded, or its log is damaged and shows no `suspend` record of that run and there is no older checkpoint, THE SYSTEM
SHALL end the run `FAILED` without handing anything to the guest, so an approved tool is not run, and take its session
down the way a failed resume does today.
Proves: an-approved-action-does-not-run-when-the-past-cannot-be-loaded; Unproven for a denial, an answer, a gate and a
damaged log (unit test: api::thread_start_tests::a_failed_resume_load_ends_the_run_for_every_decision)
Status: met

**RN-R57** WHEN a run parked for an approval or a question is resumed, and its log reads intact and holds no `suspend`
record of that run, or the run's older checkpoint is at least as new as that record, THE SYSTEM SHALL resume as today.
Proves: Unproven (existing unit test, must stay green: api::thread_start_tests::
a_run_parked_before_the_switch_keeps_its_legacy_checkpoint_until_a_newer_suspend; new unit test:
api::thread_start_tests::a_resume_without_a_suspend_record_goes_on_as_today)
Status: met

**RN-R58** WHEN a run is picked up after a crash, its log reads intact and shows that the model had decided nothing,
and the past then can't be loaded, THE SYSTEM SHALL end the run `FAILED` before it hands the task to the new guest.
Proves: Unproven (unit test: api::resume_run::tests::a_restart_from_the_beginning_stops_when_the_past_cannot_load; a
scenario would depend on killing the guest before its first request is logged)
Status: met

**RN-R59** WHEN a thread has no earlier turns, or only an old timeline and no log messages, and preparing it succeeds
THE SYSTEM SHALL start the run as today.
Proves: Unproven (existing unit tests, must stay green: api::thread_start_tests::a_thread_with_no_history_starts_fresh,
api::thread_start_tests::a_timeline_only_thread_replays_once_and_names_its_runs)
Status: met

**RN-R60** **[P3]** WHEN a run parked at a playbook gate is resumed by a decision or by the gate's timeout, and holds no older
checkpoint, THE SYSTEM SHALL give the guest the thread's past from the log, including what the run did before the gate,
followed by the gate's decision, and SHALL NOT hide any earlier turn.
Proves: a-gate-decision-keeps-the-earlier-conversation
Status: met

## Scenarios

New, written first as `pending`, `needs: process` with the mock model:

| Scenario | What happens | Proves |
|---|---|---|
| `a-run-stops-when-its-past-cannot-be-loaded` | The person chats. Loading is made to fail. The next message ends `FAILED` with the RN-R52 text, a `context_unavailable` event, no `inference.completed`, and no `rollback` or `compaction` record in the thread. Loading works again. The same message succeeds, and the mock answers only when it sees the first message. | RN-R51 to RN-R54 |
| `an-approved-action-does-not-run-when-the-past-cannot-be-loaded` | The agent asks to write a file and waits. Loading is made to fail. The person approves. The run ends `FAILED` with the RN-R52 text and the file does not exist. Loading works again, and the next message sees the earlier conversation. | RN-R52, RN-R54, RN-R56 |
| `a-gate-decision-keeps-the-earlier-conversation` | The person starts a playbook. The agent does its first step and waits at a gate. The gate is decided and the run finishes. The thread has no `rollback` record, and a follow-up message is answered only when the mock sees the step done before the gate. | RN-R60 |

The third must fail first on today's code: that proves the gate finding, which so far is read in the code only.

The first two need one new runner step, `thread-context: { fail: true | false }`. It sets a marker file in the node's state, and
staging a context fails while the marker is there. The check is compiled only with the test-only `process-guest`
feature, so no release build has it.

## Docs

`docs/src/content/docs/telemetry/event-catalog.md` moves `vam.v1.thread.context_unavailable` from the names-only list to the event
table: when it is sent, that the run ends, and its `error` field.

## Changes to approved requirements and design

| Item | Change | Approval |
|---|---|---|
| Design section 10, answer 2 | **[P1]** A past over the 16 MiB guard gets its own text, because trying again can't help | Roshan 2026-12-24, with this spec |
| Design section 10, answer 2 | **[P2]** Names what happens to an approval: the run ends, the approved action does not run, and the person asks again | Roshan 2026-12-24, with this spec |
| Design section 9, RN3 | **[P3]** Adds the gate resume (RN-R60), which the design did not know about | Roshan 2026-12-24, with this spec |
| Design section 10, answer 2 | A failed run also carries `reason: thread_context_unavailable`, a new value in an existing field | Roshan 2026-12-24, with this spec |

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
