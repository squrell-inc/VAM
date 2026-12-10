---
feature: Task board
code: TB
lane: task-board (branch feat/task-board, VAM and Squrell-App)
phase: TB5
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation
design: design/task-board.md (§2 flow, §4 outcomes, §9 "App (Squrell-App)", GET /v1/stream and GET /v1/runs/{id}/status, §10, §11 rows 3 and 7, §5 TB5; questions 1, 4 and 5)
depends_on: [TB3, TB4]   # their JSON, not their builds: scenarios run against a mocked vamd
tracker: .cursor/workstreams/task-board.md
new_routes: []      # TB5 adds no vamd route, field, event or protocol
changed_routes: []  # it reads only what TB1, TB3 and TB4 froze
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - Tracker decision 2 (Roshan 2026-12-10): no plan route; the thread read's `plan` carries the board (TB-R12)
  - Tracker decision 3: this lane's routes are only `GET /v1/runs/{id}/status` (TB-R33..R37) and `GET /v1/stream` (TB-R39..R46)
  - T5 (Roshan 2026-12-09): one resumable SSE stream read with `fetch` and a bearer header, not `EventSource`; polling stays as fall-back
  - Design question 4: the stream is for signed-in people only; App keys get 403
  - Board text is the agent's text, shown as data, never parsed (TB-R15, design §10)
  - App tests run in the Squrell-App PR test workflow (`.github/workflows/pr-tests.yml`; PA4 owner decision 11)
---

# TB5: App board

Notes:

- File and line references are Squrell-App main `b92746d`; re-check at /build.
- **Where it fits.** The chat page already pins a header strip above the chat for thread origin and
  child agents (`src/pages/ChatPage.tsx:489-499`, `ThreadChildrenPanel` in
  `src/components/chat/ThreadOrigin.tsx:63`). The board panel goes in that strip. The thread read
  is `fetchThreadRead` / `parseThreadRead` (`src/services/workspaces.ts:1233, 1271`), held per
  thread by `useThreadRead` (`src/hooks/useThreadRead.ts`, 10 s re-read while a child is live,
  `CHILD_REFRESH_MS` in `src/utils/childRefresh.ts:21`). The live run is `currentActiveRunUrn`
  (`ChatPage.tsx:416`).
- **Transport.** The web build calls vamd with `fetch` and a bearer token (`getAuthToken`,
  `buildRequestUrl`, `src/services/apiClient.ts:220, 276, 402`). Tauri builds (desktop and mobile)
  go through Rust commands that hold the token (`vamd_get`, `src-tauri/src/lib.rs:393`), so a
  webview `fetch` stream cannot authenticate there. First cut: the stream runs on web and mobile
  web; Tauri builds keep polling. The status read uses `vamd_get`, so it works everywhere with no
  Rust change.
- **Payload shapes.** The thread read's `plan` items carry `status`; `plan.snapshot` steps carry
  `state` (`crates/vam-orchestrator/src/task_board.rs:184, 226` on the lane). Event payloads name
  `threadId` but not the Space, so the app ties an event to the open thread through its `runId`.
- **How proofs run.** `yarn test` (vitest) and `yarn test:e2e --project='Desktop Web'
  e2e/task-board.spec.ts` (Playwright against `yarn dev`, vamd mocked), in the style of
  `e2e/ask-colleague.spec.ts` with a stateful mock `e2e/fixtures/taskBoardMock.ts` on top of
  `e2e/fixtures/myAssistantMock.ts`. A stream is mocked by answering `/v1/stream` with a finished
  `text/event-stream` body. When the body ends the client reopens, and the mock checks the
  reopen's `Last-Event-ID`. Bodies follow the TB1/TB3/TB4 JSON. One pass on JSON captured from
  the VAM lane (under `e2e/fixtures/tb5/`) closes the phase. Requirement ids never appear in test
  or fixture files.

## Intent

A person opening a thread sees the agent's plan as a pinned checklist: each step, its state, and
who does it. While a task runs the checklist moves within about a second, from one live stream
the app opens once per sign-in. If the connection drops, the stream resumes from the last event
it saw. A "Where are you?" button shows the host's status lines at once, without sending
anything to the agent. When the stream cannot open, the board still updates from the thread read.
Nothing else in the app changes.

## Out of scope

- Any vamd or Rust change; any new route, field or event.
- Grey step lines inside the chat, and the other items under "Later, tracked".
- Live board for runs of other people in a shared Space: they see it on the next thread read
  (the stream carries only the caller's own runs, TB-R40).
- Writing through the stream (steer, stop and questions stay as they are); second-cut items
  (summary sentence, `ASK`, `reply.delta`).

## Allowed routes

None new. Reads `GET /v1/workspaces/{id}/threads/{thread}` (`plan`), `GET /v1/stream` and
`GET /v1/runs/{id}/status`, as frozen by TB1, TB4 and TB3.

## Requirements

### Board

**TB-R48.** WHEN the thread read carries `plan {seq, items[]}` THE SYSTEM SHALL read it into `ThreadRead.plan` (`parseThreadRead`): per item `id`, `content`, `status` and, when present, `assignee`, `note`, `agentState`, `link {kind, id}`. Items without `id` or `content`, or with a status outside the six board states, are skipped. A malformed `plan` means no plan, and the rest of the read still loads.
Unit tests: `src/services/threadRead.test.ts` "reads the board plan", "skips malformed plan items" (new)
Status: approved

**TB-R49.** WHEN the open thread has a plan with at least one item THE SYSTEM SHALL show a pinned board panel in the chat header strip with the title `Plan · {completed} of {total} done` and one row per step in order. Each row shows a mark for its state, the content, and a label for who does it: `agent:<name>` shows the name, `person:<id>` shows "a colleague", `background` shows "background", `self` shows no label. A `blocked` step also shows its note. A step whose `agentState` differs from its state adds "agent says {agentState}". The panel opens and closes with one toggle. All board text is plain text, never markdown or HTML. With no plan there is no panel.
Scenario: `a-planned-thread-shows-its-pinned-board` (new); unit tests `src/components/chat/ThreadBoardPanel.test.tsx` (new)
Status: approved

### Stream client

**TB-R50.** WHEN a person is signed in on the web or mobile-web build THE SYSTEM SHALL open one `GET /v1/stream` for the whole app with `fetch` streaming, sending `Authorization: Bearer`, `Accept: text/event-stream`, `X-Vam-Surface: app` and `X-Instance-Url` as REST calls do. The stream is mounted once per sign-in, beside `WorkspaceChatProvider` (`src/App.tsx:355`, keyed by `sessionEpoch`), and closed on sign-out. Tauri builds open no stream.
Unit tests: `src/services/liveStream.test.ts` "opens one stream with the bearer header", "opens none under Tauri" (new)
Status: approved

**TB-R51.** WHEN stream bytes arrive THE SYSTEM SHALL parse server-sent events: `id`, `event`, `data` (multi-line `data` joined with newlines), ignoring comment lines (heartbeats) and events with `data` that is not JSON `{runId, payload}`. An event over 256 KiB drops the connection.
Unit tests: `liveStream.test.ts` "parses ids, types and multi-line data", "ignores heartbeats and bad data" (new)
Status: approved

**TB-R52.** WHEN the stream ends or fails THE SYSTEM SHALL reopen it with `Last-Event-ID` set to the last id seen. Retries wait 1, 2, 4, 8, 16, then 30 s, and the wait resets only after a connection has lived 60 s. The stream reopens at once when the page becomes visible again. 45 s with no event and no heartbeat counts as a drop.
Scenario: `a-dropped-stream-resumes-from-its-last-id` (new); unit tests `liveStream.test.ts` "backs off and resumes with Last-Event-ID", "treats 45 s of silence as a drop" (new, fake timers)
Status: approved

**TB-R53.** WHEN opening the stream answers 404 (a node without it) or 403 (App key or missing scope) THE SYSTEM SHALL not reopen it for this sign-in. A 401 SHALL reopen with the retry waits, using the current token. After 3 401s in a row the stream stops. The app SHALL expose the stream state as `live`, `down` or `off`.
Unit test: `liveStream.test.ts` "stops on 404 and 403, retries 401 three times" (new)
Status: approved

**TB-R54.** WHEN a `stream.reset` event arrives THE SYSTEM SHALL take `data.latest` as the last id and re-read the open thread (board and status line), then go on with live events.
Scenario: `a-stream-reset-reloads-the-board` (new)
Status: approved

### Live board and fall-back

**TB-R55.** WHEN a `vam.v1.plan.snapshot` arrives with the open thread's `threadId` and a `runId` that the app's run list places in the open Space THE SYSTEM SHALL replace the board with its steps, but only if `version` is greater than the board's shown `seq` (an older or equal version is ignored). When the `threadId` matches but the run is not in the list, it SHALL re-read the thread instead. For a `vam.v1.plan.step` on the open thread it SHALL show the event's `line` under the panel title as the latest change, in plain text. The run-id form is checked at /build against `RunStatusSummary.runId.urn`.
Scenario: `the-board-moves-live-from-the-stream` (new; asserts no second thread read)
Status: approved

**TB-R56.** WHILE the stream is not `live` and the open thread has an active run THE SYSTEM SHALL re-read the thread every 10 s and on window focus (`useThreadRead`), and once more when the run ends. Run polling (`pollRunUntilTerminal`, `workspaces.ts:1420`) and the 60-s notification poll (`src/services/notifications.ts:233`) stay as they are, whether or not the stream is live.
Scenario: `without-the-stream-the-board-still-updates` (new; stream answers 404)
Status: approved

### Where are you

**TB-R57.** WHEN the open thread has a live run THE SYSTEM SHALL show a "Where are you?" button, on the panel or above the composer when there is no plan. Pressing it reads `GET /v1/runs/{id}/status` (`apiGet` with `vamd_get`) and shows its `lines[]` (at most 10) as plain text. While the lines are shown, they re-read on each `plan.step` of that run, at most once per 5 s. A failed read shows "Status not available" and is not retried on its own. Pressing the button SHALL never post a message, steer or question to the run.
Scenario: `where-are-you-shows-host-lines-without-a-message` (new; asserts no `POST /v1/runs/{id}/messages`); unit tests `src/services/runStatus.test.ts` (new)
Status: approved

### Tests

**TB-R58.** WHEN TB5 ships THE SYSTEM SHALL keep every mocked spec in `E2E_SPECS` (`.github/workflows/pr-tests.yml:26-39`) green: every shared vamd mock in `e2e/fixtures/` that records unmocked calls answers `GET /v1/stream` with 404, as an older node would. `e2e/task-board.spec.ts` SHALL be added to `E2E_SPECS`.
Check: Squrell-App PR tests CI
Status: approved

## Scenarios (new, `e2e/task-board.spec.ts`, Desktop Web)

- `a-planned-thread-shows-its-pinned-board`: the thread read has 3 steps (one `completed`, one `in_progress` assigned `agent:finance`, one `blocked` with a note); the panel shows `Plan · 1 of 3 done`, the label and the note. A second thread with a log-only plan (no assignee) shows the same panel without labels.
- `the-board-moves-live-from-the-stream`: the stream sends `plan.snapshot` (version 3) and `plan.step` for the open thread; step 2 shows done and the line appears with no thread re-read. A stale snapshot (version 2) changes nothing.
- `a-dropped-stream-resumes-from-its-last-id`: the first body ends after id 42; the reopen carries `Last-Event-ID: 42` and gets id 43, which the board shows once.
- `a-stream-reset-reloads-the-board`: the stream sends `stream.reset`; the app re-reads the thread and shows the new board.
- `without-the-stream-the-board-still-updates`: `/v1/stream` answers 404, which opens no retry; with a run active, the next thread re-read shows the moved step.
- `where-are-you-shows-host-lines-without-a-message`: a live run; pressing "Where are you?" shows the status lines, and no message, steer or question call is made.

## Later, tracked

- Grey step lines inside the chat from `plan.step`, and from run events after a reload.
- The Tauri stream reader in Rust forwarding events to the window (design §9), for desktop and mobile builds.
- Slowing or stopping run and notification polling while the stream is live; using
  `notifications.changed` to refresh the bell; reading run state from the stream.
- One stream per browser across tabs (today each tab opens its own; the 5th closes the oldest, TB-R45).
- Display names for `person:` assignees; an elapsed timer on the status lines; a remembered panel open state.

## Spec changes

None yet.
