# Task board and steer ingest (harness lane 3)

Status: approved (coordinator, under Roshan's harness delegation, 2026-12-10); Roshan chose to drop the separate plan route (2026-12-10) · lane `feat/task-board` · spec code `TB` · specs at `spec/features/task-board/`
Read against VAM main `0ae71a9` (rc.6) and Squrell-App main `b92746d`.
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw), lane 3. Detail page: [To-dos, progress and background agents](https://claude.ai/artifact/J3JcdD7C2WNUuJo4bKNL2s). Research: `resourceful-harness/research/5` and `7`.

## 1. What it solves

The agent's to-do list is a file nobody sees, "where are you?" costs a model turn, and the app polls every 2 seconds. This lane makes the plan a host record (the task board), answers status from host facts with no model, pushes changes to the app on one live stream, and keeps the person's mid-task messages as memory episodes.

## 2. How it works

```mermaid
flowchart TD
  A["Agent calls todo_write (states, assignee, note)"] --> C["vamd permission check (security.rs) allows it"]
  C --> B["vamd writes the board: run_plans rows"]
  B --> E1["Event vam.v1.plan.snapshot"]
  B --> E2["Event vam.v1.plan.step per changed step, with a host-written line"]
  H1["delegate_run or ask_person with step"] --> L["vamd links the step to the delegation or request row"]
  L --> T["Child report, reply, decline or expiry: vamd moves the step"]
  T --> E2
  E1 --> S["GET /v1/stream (SSE) to the signed-in app"]
  E2 --> S
  S --> APP["App: pinned checklist + grey step lines"]
  APP -->|"Where are you?"| ST["GET /v1/runs/{id}/status: fixed lines, no model"]
  P["Person sends a steer"] --> IN["run_inbox"]
  IN -->|"guest applies it"| D["Delivered: vamd sends the text to memory ingest, then clears it"]
```

```mermaid
sequenceDiagram
  participant App
  participant V as vamd
  participant G as Agent (guest)
  participant M as Memory broker
  App->>V: GET /v1/stream (Last-Event-ID: 812)
  V-->>App: replay events after 812, then live
  G->>V: todo_write [1 done, 2 in_progress assignee agent:finance]
  V->>V: allow, upsert run_plans, emit plan.snapshot + plan.step
  V-->>App: plan.step "Started step 2 of 5: vendor check (Finance agent)"
  G->>V: delegate_run {agent: finance, step: "2"}
  V->>V: delegation row gets plan_step = 2
  App->>V: POST /v1/runs/{id}/messages "also check March"
  G->>V: PullInbox ack seq 4
  V->>M: ingest "also check March" (key ingest:run:steer:4)
  V->>V: mark delivered, clear text
  App->>V: GET /v1/runs/{id}/status
  V-->>App: state, current step, last tool, waiting on Finance agent
  V->>V: child report arrives
  V-->>App: plan.step "Step 2 done by Finance agent"
```

```mermaid
stateDiagram-v2
  [*] --> pending
  pending --> in_progress
  in_progress --> blocked
  blocked --> in_progress
  in_progress --> completed
  pending --> canceled
  in_progress --> canceled
  in_progress --> failed: host only (hand-off failed)
  completed --> [*]
  canceled --> [*]
  failed --> [*]
```

Rules:

- The agent ticks steps it does itself. vamd ticks a linked step from its own records (delegation report, request reply, decline, expiry). A linked step shows the host state, and the agent's last tick beside it.
- Only `failed` is host-only. The agent cannot write `failed`; it writes `blocked` or `canceled`.
- Step lines are written by vamd from the board change, never by the model, and do not count against the agent's post cap.
- Polling stays. The stream is an extra door to the same events.

## 3. Issues found, and how this design fixes them

| Problem today | Fix |
|---|---|
| `todo_write` saves `.vam/agent/todos.json` (`vam-runtime/src/primitives.rs:683`); the app never shows it. The thread read derives a `plan` from the log (`api/threads.rs:378`) but the app doesn't use it | vamd keeps the plan as `run_plans` rows at the permission check (`security.rs:570, 679`) and sends `plan.*` events; the app pins a checklist |
| "Where are you?" is a steer: it waits for the next turn boundary and costs a model turn | `GET /v1/runs/{id}/status` answers from stored rows with fixed lines, no model |
| Steps handed to another agent or a person are invisible | Optional `step` on `delegate_run` and `ask_person`; vamd moves the step when the report, reply, decline or expiry arrives |
| Updates depend on the model remembering to post (`instruction.rs:241`) | vamd writes a step line for every board change |
| The app polls runs every 2 s and notifications every 60 s; nothing is pushed | One resumable SSE stream over the outbox sequence the app already reads; polling stays as fall-back |
| Only a run's first prompt becomes a memory episode (`memory_ingest.rs:3-4`); mid-task messages are lost to memory | Delivered steers are ingested under the same gates (approved N4) |
| The steer text is cleared on delivery (`inbox.rs:7-8`) | Ingest reads the text in the same step, before it is cleared; nothing is kept longer |

## 4. Outcomes

**Will be true:** a long job shows a live, pinned checklist with who does each step; "where are you?" is answered at once, even mid tool call or while parked; steps handed to other agents or people tick themselves off; the app gets changes in about a second without polling; what the person says mid-task reaches their memory.

**Will not be true yet:** no model summary sentence, no side questions (`ASK`), no streamed reply text (second cut); no background agents (lane 7); no stream for App keys or the SDK; no "approve the plan first".

## 5. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| TB1 Board record | `todo_write` states/assignee/note, `run_plans`, plan events, thread `plan` from the board, Space erase | M | — |
| TB2 Steer ingest | Delivered steers become episodes under MEI gates | S | — (parallel with TB1) |
| TB3 Hand-offs and status | `step` on `delegate_run`/`ask_person`, host ticks, `GET /v1/runs/{id}/status` | S–M | TB1 |
| TB4 Live stream | `GET /v1/stream` with replay, heartbeat, reset, limits | M | TB1 |
| TB5 App board | Pinned checklist, step lines, status chip, stream client with polling fall-back (Squrell-App) | M | TB3, TB4 |
| TB6 Recitation on | `context.reciteTodo` on by default when a board exists, after one benchmark run | S | TB1; Roshan's word for the paid run |

## 6. Questions

1. Drop the separate `GET /v1/threads/{id}/plan` route and carry the board on the existing thread read? **Recommended: yes** (fewer routes; T1's status route stays).
2. `todo_write` states: five agent states plus host-only `failed`, small alias list, other values refused? **Recommended: yes.**
3. Unknown `step` on a hand-off: call goes ahead unlinked, with a note in the result? **Recommended: yes**, never block work on bookkeeping.
4. Stream for signed-in people only in the first cut (no App keys)? **Recommended: yes**; SDK streaming later.
5. Notifications on the stream as a live hint only, no replay? **Recommended: yes.**
6. Limits: 50 steps per thread, content 500 chars, note 200, 4 streams per person, replay 1,000 events or 24 h? **Recommended: yes.**
7. **For Roshan, by name:** TB6 needs one short paid benchmark run (Haiku 5.5, recitation on vs off on a planned task). **Recommended: approve one run when TB6 starts.**

## 7. Please confirm

Please confirm this design and questions 1 to 6; Roshan answers question 7 when TB6 starts.
## 8. Data

| Table / field | Type | Written by | Notes |
|---|---|---|---|
| `run_plans` (new) | one row per step | vamd only | Key `(space_id, thread_id, step_id)` |
| · `position` | INTEGER | vamd | Order the agent gave |
| · `content` | TEXT ≤ 500 chars | from `todo_write` | |
| · `state` | TEXT: `pending`, `in_progress`, `blocked`, `completed`, `canceled`, `failed` | agent (via `todo_write`) or vamd | `failed` by vamd only |
| · `assignee` | TEXT: `self`, `agent:<name>`, `person:<user id>`, `background` | from `todo_write` | `background` reserved for lane 7 |
| · `note` | TEXT ≤ 200 chars | from `todo_write` | |
| · `agent_state` | TEXT | vamd | The agent's last tick, kept when vamd moves a linked step |
| · `link_kind`, `link_id` | TEXT, nullable | vamd | `delegation` + child run id, or `request` + request id |
| · `run_id`, `updated_at` | TEXT, INTEGER | vamd | Last run that changed the row |
| `delegations.plan_step` (new column) | TEXT, nullable | vamd | Step named by `delegate_run` |
| `requests.plan_step` (new column) | TEXT, nullable | vamd | Step named by `ask_person` |

Limits: 50 steps per thread. `run_plans` rows go with Space erase (`app_retention::erase_space_rows`) and are kept with the thread otherwise.

## 9. Interfaces

### Changed built-in tool: `todo_write` (side effect: mutable local, as today)

- Input per item: `id`, `content`, `status` (required, as today) plus optional `assignee` and `note`.
- `status` accepts `pending`, `in_progress`, `blocked`, `completed`, `canceled`. Aliases `done` → `completed`, `todo` → `pending`, `cancelled` → `canceled`. Any other value is refused with a tool error naming the allowed values. Old calls (`pending`, `in_progress`, `completed`) stay valid.
- Output: as today. The guest file `.vam/agent/todos.json` stays the agent's own note.
- Tool text gains the rules: plan when the job has 3 or more steps, several asks or long work; keep one step `in_progress`; tick as you go; say who does a step; post a short `post_message` when something surprising turns up.

### Changed host tools: `delegate_run`, `ask_person`

- New optional input `step` (string, a step id of this thread's board).
- A known step is linked; the step moves to `in_progress` with that assignee. An unknown step does not block the call: it goes ahead unlinked, and the tool result adds "step N not found on the board, not linked".

### Changed route: `GET /v1/workspaces/{id}/threads/{thread}` and `.../messages`

- The existing `plan` field reads from the board instead of re-deriving from the thread log. Same `{seq, items}` shape, items gain `assignee`, `note`, `agentState`, `link`. `seq` becomes the board version. Falls back to the log reading for threads that have no board rows (older threads).

### New route: `GET /v1/runs/{id}/status` (approved T1)

- Scope `runs:read`; same visibility as `GET /v1/runs/{id}`.
- Response:

```json
{
  "runId": "...", "state": "RUNNING", "elapsedSec": 812,
  "currentStep": {"id": "2", "content": "Vendor check", "since": "..."},
  "lastTool": {"name": "read_file", "at": "..."},
  "waitingOn": [{"kind": "delegation", "id": "...", "label": "Finance agent", "since": "..."}],
  "spend": {"costMicros": 41200, "tokens": 18300},
  "steps": [{"id": "1", "content": "Pull invoices", "state": "completed", "assignee": "self", "line": "Done by the agent, 10:02"}],
  "lines": ["Step 2 of 5: vendor check, Finance agent, running 12 min"]
}
```

- `waitingOn.kind`: `approval`, `question`, `request`, `delegation`. Lines are fixed templates over stored rows; no model call, no text from tool results.
- Errors: 401 no auth; 403 missing scope; 404 unknown or foreign run (same as today's run read). A finished run answers with its final state and board.

### New route: `GET /v1/stream` (approved T5)

- Server-sent events, `text/event-stream`. Signed-in people only (user tokens); App keys get 403 in the first cut.
- Resume: `Last-Event-ID` header or `?after=<seq>`. `id` is the `workflow_outbox` sequence; `event` is the event type; `data` is `{runId, payload}`.
- Carries: outbox events of runs the caller owns (run state, `inbox.*`, `plan.snapshot`, `plan.step`, approvals and question cards already in the outbox), and a live-only `notifications.changed` hint (no replay; the app re-reads `/v1/notifications/summary` on reconnect).
- Heartbeat comment every 20 s. Replay at most 1,000 events or 24 h; beyond that one `stream.reset` event tells the app to reload with REST.
- Limits: 4 open streams per person; a 5th closes the oldest.
- The app reads it with `fetch` streaming (bearer header), not `EventSource`. The desktop app reads it in Rust and forwards events to the window.

### New event kinds (stored in the outbox)

- `vam.v1.plan.snapshot` `{threadId, version, steps[]}` on each board write.
- `vam.v1.plan.step` `{threadId, stepId, from, to, by: "agent"|"host", line}` per changed step.

### Steer ingest (host behaviour, no route, no proto change)

- When a steer is acknowledged as delivered (`inbox::ack_through`), vamd reads its text before it is cleared and calls the memory broker's host-only `ingest`, with key `ingest:<run_id>:steer:<seq>` and `said_at` = the steer's received time.
- Same gates as the prompt ingest (MEI-R3): a person's own run (no `runs.source`), not an App run, not a shared-App run, caller stamp clean. And the steer's `owner_user_id` must be the run's person.
- Never ingested: QUEUE messages (they become runs and their prompt is ingested already), step lines, status lines, tool or model text, review-card bodies.

### App (Squrell-App)

- Native pinned checklist panel on the chat for the current thread, from `plan` and `plan.*` events.
- Grey step lines in the chat from `plan.step`.
- "Where are you?" chip on a live run, showing `/status` lines.
- One stream client per signed-in app; polling (`pollRunUntilTerminal`, notifications every 60 s) stays as the fall-back when the stream cannot open.

## 10. Permissions and safety

- Board read = thread access (locked decision 23: workspace access is conversation access). Status = run read. Stream = only the caller's own runs and their own notifications.
- vamd mirrors a `todo_write` only after Cedar allows it. A denied call writes nothing.
- Board text is the agent's text: shown as data, capped, never used by vamd to decide anything.
- Linked steps move only from host rows (delegations, requests). A model cannot tick a linked step to `failed`, and its tick on a linked step is kept apart as `agentState`.
- Steer ingest follows the existing MEI gates; nothing in a shared App or an App run is ingested.
- No receipt change in the first cut.

## 11. Failure paths

| Case | What happens |
|---|---|
| vamd allows `todo_write`, guest then fails to write the file | Board shows the plan anyway (it is "agent says"); the next `todo_write` merges again |
| Stop with rollback | vamd rebuilds the thread's board from the log (existing `plan_from_records`, now reading assignee and note) and emits a snapshot |
| vamd restart | Board is in SQLite; streams drop and clients reconnect with their last id |
| Delegated child fails, is stopped, or its agent is revoked | Delegation ends failed; linked step goes `failed` with a host line |
| Request expires (14 days) or is declined | Linked step goes `blocked` with "Priya declined" or "expired" line; the agent decides next |
| Space deleted or erased | `run_plans` rows erased with the Space; streams for its runs end |
| Stream too far behind | `stream.reset`; app reloads with REST |
| Memory broker down at steer ingest | Outcome `unavailable` event, no retry, steer still delivered (as prompt ingest today) |

## 12. What it changes in existing designs

| Item | Effect |
|---|---|
| `todo_write` (agent-runtime) | Extends: fixed states, `assignee`, `note`, firmer tool text |
| Thread read `plan` field | Extends: reads the board, more fields, same shape |
| `delegate_run` (primary agent), `ask_person` (ask a colleague) | Extends: optional `step` |
| Outbox events, app polling | Extends: two event kinds, SSE door; polling kept |
| Steer at turn boundary, Stop rollback, delegation limits | No change |
| Memory ingest rule "the run's prompt and nothing else" (MEI) | Deviates, approved (N4) |
| `context.reciteTodo` default off | Deviates, approved (T4), only after one benchmark run (phase TB6) |
| Approved route `GET /v1/threads/{id}/plan` (T1) | Not built (Roshan, 2026-12-10): thread ids are only unique inside a Space, and the existing thread read already carries `plan`. Removes a route; no new one |

## 13. Later, tracked

- Second cut (approved): one-sentence status summary by a small model; inbox mode `ASK` for side questions (T2) with `status_questions` and their ingest; `reply.delta` reply chunks on the stream.
- vamd posts a board line when a planned job goes 2 minutes without a post or step change.
- Stream for App keys and the SDK; phone push; step-change notifications.
- "Approve the plan first" for long or costly tasks; automatic steer-or-question routing.
- Board rows for background agents (lane 7 uses `background`), in-VM workers and processes (long-work).
- Board as ledger items: done in ledger views LV1 (`design/ledger-views.md`). Past plans as a memory kind (N3, later).

