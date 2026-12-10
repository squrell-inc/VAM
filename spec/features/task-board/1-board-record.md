---
feature: Task board
code: TB
lane: task-board (branch feat/task-board)
phase: TB1
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation; Roshan confirmed in thread 2026-12-10 03:53Z
design: design/task-board.md (§2 rules, §8 Data run_plans, §9 todo_write and thread read `plan`, §10, §11 rows 1, 2 and 6, §12, §5 TB1; questions 2 and 6)
tracker: .cursor/workstreams/task-board.md (to be created at breakdown)
new_routes: []
changed_routes:
  - GET /v1/workspaces/{id}/threads/{thread} (field `plan`, additive)
  - GET /v1/workspaces/{id}/threads/{thread}/messages (field `plan`, additive)
locked_decisions_relied_on:
  - Agent-runtime 23: workspace access is conversation access; the board is read with the thread
  - Harness decision 6: Cedar gates every call; vamd mirrors only an allowed call
  - Ledger and memory rule N0: the board is host truth about the work, never memory
  - T1 (Roshan 2026-12-09), run_plans and plan events; separate plan route dropped (Roshan 2026-12-10)
  - T3 (Roshan 2026-12-09): todo_write gains states, assignee, note; old calls stay valid
---

# TB1: Board record

Notes: read against VAM main `0ae71a9`. The guest tool is `vam-runtime/src/primitives.rs:683`
(file `.vam/agent/todos.json`, merge by id). The host already sees the full call at the
permission check (`vam-orchestrator/src/security.rs:570, 638, 679`) and checks arguments in
`vam-spec/src/call_check.rs` (schema at line 283). The thread read folds a plan from the log
(`api/threads.rs:378` `plan_from_records`); the app does not read it yet.

## Intent

When the agent writes its to-do list, vamd keeps it as the thread's task board: one `run_plans`
row per step, written only after Cedar allows the call. Each write sends a `plan.snapshot` event
and one `plan.step` event per step that started, finished, was blocked or canceled, with a short
line written by vamd. The thread read's `plan` field reads the board. `todo_write` gets fixed
states, an optional `assignee` and `note`, and firmer tool text. Nothing else changes for the
guest: its file stays its own note.

## Out of scope

- `step` on hand-off tools, host ticks, the status route (TB3); the stream (TB4); the app (TB5);
  steer ingest (TB2); recitation default (TB6).
- Board rows for background agents beyond accepting `assignee: background` (lane 7).
- Any receipt change; any change to `context.reciteTodo` or the recitation note.
- Deleting steps (the agent cancels them).

## Allowed routes

No new route. The two thread reads above gain fields inside `plan`; `docs/api/openapi.yaml`
is updated for them.

## Requirements

### todo_write

**TB-R1.** WHEN the model calls `todo_write` THE SYSTEM SHALL accept, per item, `id` (non-empty), `content` and `status` (required, as today) and optional `assignee` and `note`, in the guest tool, the advertised schema (`primitives.rs` ToolSpec) and the host call check (`call_check.rs`).
Scenario: `a-planned-task-shows-its-board-on-the-thread` (new); unit tests `todo_write_accepts_assignee_and_note` (new, guest), `call_check_todo_write_new_fields` (new)
Status: approved

**TB-R2.** WHEN `status` is one of `pending`, `in_progress`, `blocked`, `completed`, `canceled`, or an alias `done` (→ `completed`), `todo` (→ `pending`), `cancelled` (→ `canceled`), THE SYSTEM SHALL store the canonical state in the guest file and the board.
Scenario: `old-todo-calls-still-work` (new; uses `pending`, `in_progress`, `completed`, `done`); unit test `todo_status_aliases_map` (new)
Status: approved

**TB-R3.** WHEN `status` is any other value, including `failed`, THE SYSTEM SHALL refuse the whole call at the host call check with a tool error naming the five allowed states, and write nothing to the board or the guest file.
Scenario: `a-bad-todo-state-is-refused-and-the-board-is-unchanged` (new)
Status: approved

**TB-R4.** WHEN `assignee` is present THE SYSTEM SHALL accept only `self`, `background`, `agent:<name>` (name 1 to 64 chars, no whitespace) or `person:<user id>` (1 to 64 chars), and refuse the call otherwise with a tool error naming the forms. A missing `assignee` means `self`.
Scenario: `a-bad-todo-state-is-refused-and-the-board-is-unchanged` (new; second call with `assignee: "Bob"`); unit test `todo_assignee_forms` (new)
Status: approved

**TB-R5.** WHEN an item's `content` is over 500 chars or `note` over 200 chars, or the merged board would hold more than 50 steps, THE SYSTEM SHALL refuse the call with a tool error naming the limit.
Unit tests: `todo_content_and_note_caps` (new), `board_caps_at_50_steps` (new)
Status: approved

**TB-R6.** THE SYSTEM SHALL describe `todo_write` in its ToolSpec as: plan when the job has 3 or more steps, several asks or long work; keep one step `in_progress`; tick each step as it ends; set `assignee` when someone else does a step; use `blocked` with a `note` saying what it waits on. The prompt line on progress posts (`instruction.rs:241`) SHALL say to post when something surprising turns up, and that vamd shows step changes itself.
Unit test: `todo_write_description_has_plan_rules` (new)
Status: approved

### The board

**TB-R7.** WHEN vamd starts on an existing or fresh database THE SYSTEM SHALL have table `run_plans` with key `(space_id, thread_id, step_id)` and columns `position INTEGER`, `content TEXT`, `state TEXT`, `assignee TEXT`, `note TEXT`, `agent_state TEXT`, `link_kind TEXT NULL`, `link_id TEXT NULL`, `version INTEGER`, `run_id TEXT`, `updated_at INTEGER`.
Unit test: `run_plans_table_created` (new)
Status: approved

**TB-R8.** WHEN Cedar allows a `todo_write` call and the call check passes THE SYSTEM SHALL, in one transaction, upsert one row per item into the board of the run's Space and thread (from the session's bound run), set `agent_state` to the item's state, set `state` to the same unless the row has a `link_kind` (then `state` is kept), give new steps the next `position` in call order, bump the thread's board `version` by 1 on every written row, and record `run_id` and `updated_at`.
Scenario: `a-planned-task-shows-its-board-on-the-thread` (new); unit tests `board_upsert_merges_by_id`, `linked_step_keeps_host_state` (new)
Status: approved

**TB-R9.** WHEN Cedar denies `todo_write`, or the call check refuses it, THE SYSTEM SHALL write no board row and emit no plan event.
Scenario: `a-denied-todo-write-leaves-no-board` (new)
Status: approved

**TB-R10.** WHEN the board of a thread is written THE SYSTEM SHALL append to the run's outbox `vam.v1.plan.snapshot` `{threadId, version, steps: [{id, content, state, assignee, note, agentState}]}` in `position` order.
Scenario: `a-planned-task-shows-its-board-on-the-thread` (new; expects the event)
Status: approved

**TB-R11.** WHEN a write moves a step to `in_progress`, `completed`, `blocked` or `canceled` (from a different state, or as a new step in that state) THE SYSTEM SHALL append one `vam.v1.plan.step` `{threadId, stepId, from, to, by: "agent", line}` per such step, after the snapshot, with `line` from a fixed template: `Started step {n} of {total}: {content}`, `Step {n} done: {content}`, `Step {n} blocked: {note or content}`, `Step {n} canceled: {content}` (`n` = position, content cut to 120 chars). Steps whose state did not change get no `plan.step`.
Scenario: `a-planned-task-shows-its-board-on-the-thread` (new; expects two `plan.step` lines); unit test `step_line_templates` (new)
Status: approved

**TB-R12.** WHEN the thread read (`GET .../threads/{thread}` or `.../messages`) is answered for a thread with board rows THE SYSTEM SHALL fill `plan` from the board: `seq` = board version, `items` in `position` order with `id`, `content`, `status` (the board `state`) and, when set, `assignee`, `note`, `agentState`, `link: {kind, id}`. For a thread with no board rows it SHALL keep today's log fold.
Scenario: `a-planned-task-shows-its-board-on-the-thread` (new), `old-thread-plan-still-reads-from-the-log` (new; seeded log, no rows)
Status: approved

**TB-R13.** WHEN a Stop with rollback removes `todo_write` calls from the main lane THE SYSTEM SHALL rebuild that thread's board from the remaining log (the `plan_from_records` fold, now reading `assignee` and `note`), keeping link columns of steps that remain, deleting rows for steps no longer present, and emit one `plan.snapshot`.
Unit test: `rollback_rebuilds_the_board` (new)
Status: approved

**TB-R14.** WHEN a Space is erased (`app_retention::erase_space_rows`) THE SYSTEM SHALL delete its `run_plans` rows in the same erase.
Scenario: `space-erase-removes-the-board` (new); unit test `erase_space_rows_removes_run_plans` (new)
Status: approved

**TB-R15.** THE SYSTEM SHALL never use board text (content, note, assignee name) to decide anything: no permission, routing or link is read from it; the thread read returns it as data.
Unit test: review item; `board_text_is_not_parsed` (new, asserts link columns only change through vamd code paths)
Status: approved

**TB-R16.** WHEN TB1 ships THE SYSTEM SHALL describe the board, the `todo_write` states and the two events in `docs/` (agent tools page and events page) and `openapi.yaml` (the `plan` item fields).
Check: docs CI
Status: approved

## Scenarios (new)

- `a-planned-task-shows-its-board-on-the-thread`: mock model writes 3 steps, then moves step 1 to completed and step 2 to in_progress; expects `plan.snapshot`, two `plan.step` lines, and the thread read's `plan` with 3 items and `seq` 2.
- `old-todo-calls-still-work`: old-style call with `done`; guest file and board hold `completed`.
- `a-bad-todo-state-is-refused-and-the-board-is-unchanged`: `failed` refused, bad assignee refused, board unchanged.
- `a-denied-todo-write-leaves-no-board`: a policy denies WriteFile on the todo path; no rows, no events.
- `old-thread-plan-still-reads-from-the-log`: a thread without rows keeps today's `plan`.
- `space-erase-removes-the-board`: erase a Space with a board; thread read has no plan rows left.

Existing scenarios that must stay green: `todo-is-recited-each-turn-when-enabled`, `steer-changes-the-running-task`.

## Spec changes

None yet.
