# Workstream: Task board and steer ingest (harness lane 3)

```yaml
status: active
slug: task-board
current_phase: TB5 (Squrell-App board panel) and TB6 (recitation, paid check pending); TB1-TB4 verified
design_docs:
  - design/task-board.md
  - spec/features/task-board/
```

## Goal

The agent's to-do list becomes a host-kept task board the app shows live; "where are you?" is
answered from host facts with no model; one SSE stream pushes events; the person's mid-task
messages become memory episodes. Branch `feat/task-board` (VAM, later Squrell-App for TB5).

## Out of scope

Second cut (summary sentence, inbox mode `ASK`, `reply.delta`), the 2-minute quiet line,
background agents (lane 7), App-key streaming. See design §13.

## Locked decisions

Do not re-litigate without editing this list.

1. The board is host truth about the work (ledger rule N0), written only after Cedar allows `todo_write`.
2. No separate thread plan route; the thread read's `plan` field carries the board (Roshan, 2026-12-10).
3. Routes added by this lane: only `GET /v1/runs/{id}/status` (T1) and `GET /v1/stream` (T5).
4. Steers are ingested on delivery under the prompt-ingest gates; never in App or shared-App runs (N4).
5. Linked steps move only from host rows; the agent's tick on them is kept as `agentState`.
6. VAM commits carry only Roshan's Signed-off-by; no AI trailers.

## Phases

| Phase | Spec | Status |
|---|---|---|
| TB1 Board record | `1-board-record.md` (TB-R1..R16) | verified (W0 #393, W1 #398) |
| TB2 Steer ingest | `2-steer-ingest.md` (TB-R17..R23) | verified (W2 #397) |
| TB3 Hand-offs and status | `3-hand-offs-and-status.md` (TB-R24..R38) | verified (W3 #402, W4 #405) |
| TB4 Live stream | `4-live-stream.md` (TB-R39..R47) | verified (W5 #406) |
| TB5 App board | not written | — |
| TB6 Recitation on | not written; needs Roshan's word for one paid run | — |

### TB1 + TB2 wave plan (draft 2026-12-10)

TB1 and TB2 touch separate files (TB1: vam-runtime primitives, vam-spec call check, orchestrator
security/threads/retention; TB2: orchestrator inbox and memory_ingest), so they run in parallel
after one shared wave 0.

**Scenario delta**

| Scenario | Change | Requirement ids |
|---|---|---|
| `a-planned-task-shows-its-board-on-the-thread` | new | TB-R1, R8, R10, R11, R12 |
| `old-todo-calls-still-work` | new | TB-R2 |
| `a-bad-todo-state-is-refused-and-the-board-is-unchanged` | new | TB-R3, R4 |
| `a-denied-todo-write-leaves-no-board` | new | TB-R9 |
| `old-thread-plan-still-reads-from-the-log` | new | TB-R12 |
| `space-erase-removes-the-board` | new | TB-R14 |
| `the-assistant-recalls-what-the-person-said-mid-task` | new | TB-R17, R19, R21 |
| `a-steer-in-a-shared-app-keeps-no-episode` | new | TB-R18 |

**Waves**

| Wave | Builds | Model | Lane (VM path) | CI: | Depends on |
|---|---|---|---|---|---|
| W0 | The 8 scenarios as `pending`, red for the right reason; any small runner check needed for the thread `plan` (no behaviour) | Sonnet 5.5 low | no | the 8 scenario ids | — |
| W1 | TB1 all items: todo_write states/assignee/note in guest + call check + tool text (R1-R6); `run_plans`, mirror after Cedar allow, snapshot/step events, thread `plan` from the board, rollback rebuild, Space erase (R7-R15); docs + openapi (R16) | Sonnet 5.5 high (Cedar allow path, board write concurrency) | yes (vam-runtime guest tool) | the 6 TB1 scenarios + `todo-is-recited-each-turn-when-enabled`, `steer-changes-the-running-task` | W0 |
| W2 | TB2 all items: read steer text before clear in `ack_through`, gates, spawned ingest with steer key, `source` on `memory.ingested`, repeat-ack key (R17-R22); docs + MEI spec-change note (R23) | Sonnet 5.5 medium | no | the 2 TB2 scenarios + `steer-changes-the-running-task`, `the-assistant-recalls-what-the-person-said-in-an-earlier-thread`, `a-shared-app-run-keeps-no-episode`, `a-message-with-a-secret-is-not-kept` | W0 |

Reviewer: Sonnet 5.5 high on W1 (security path), medium on W0 and W2. One PR per wave into
`feat/task-board`, merge commit on green CI and spec review (standing approval).

**Open questions (defaults)**

1. TB-R15 "board text is never parsed" has no scenario; prove it with a unit test plus a review item. Default: yes.
2. If the e2e runner cannot assert the thread read's `plan`, W0 adds a minimal `expect: { plan: ... }` check. Default: yes, test-only.
3. W1 is one PR (guest + host) to keep CI runs down, as HB1 did. Default: yes.

### TB3 + TB4 wave plan (draft 2026-12-10)

TB3 (delegate/ask hand-offs, host ticks, `GET /v1/runs/{id}/status`) and TB4 (`GET /v1/stream` SSE)
touch different files and both routes are already in locked decision 3, so they run in parallel
after one shared wave 0.

| Scenario | Change | Requirement ids |
|---|---|---|
| `a-delegated-step-ticks-itself-off` | new | TB3 hand-off link and host tick |
| `a-step-asked-of-a-colleague-ticks-itself-off` | new | TB3 ask_person link and tick |
| `a-hand-off-to-an-unknown-step-goes-ahead` | new | TB3 unknown step |
| `where-are-you-is-answered-without-a-model-call` | new | TB3 status route |
| `the-app-stream-carries-a-runs-events-live` | new | TB4 stream |
| `a-dropped-stream-resumes-without-missing-events` | new | TB4 resume |
| `a-stream-never-shows-another-persons-run` | new | TB4 isolation |

| Wave | Builds | Model | Depends on |
|---|---|---|---|
| W3 | The 7 scenarios as `pending`, red for the right reason | Sonnet 5.5 low | TB1 (done) |
| W4 | All of TB3 in one PR (R24-R38) | Sonnet 5.5 high (ownership and Cedar on the status route) | W3 |
| W5 | All of TB4 in one PR (R39-R47) | Sonnet 5.5 high (auth, no cross-person leak) | W3 |

Reviewer: Sonnet 5.5 high on W4 and W5. Merge commit into the lane on green CI plus spec review.

## Progress log

| Date | What | Scenarios | Fix cycles |
|---|---|---|---|
| 2026-12-10 | Design + TB1-TB4 specs committed (3da87e2) | — | — |
| 2026-12-10 | W1 (TB1, TB-R1..R16) built: guest `todo_write` states/assignee/note, call check (vam-spec), `run_plans` board mirror after Cedar allow, `plan.snapshot`/`plan.step`, thread `plan` from the board, rollback rebuild, Space erase, docs + openapi; 6 TB1 scenarios + 2 kept scenarios green locally | 8/8 green | 3 (mock `afterTool` to `toolName`; event fields without `data.`; erase scenario drops the personal thread read) |
| 2026-12-10 | W0 #393, W2 (TB2, TB-R17..R23) #397 and W1 #398 merged into the lane; TB1 and TB2 specs set to verified. W1 review fixes: host gate tests, shared "Merged " constant, class A spec wording; SDK types regenerated; legacy permission test given a valid todo list. Advisory microVM lane red only on image-build scenarios (parked image lane, not this lane) | 8/8 new + 7 kept green in CI smoke | 2 (SDK types; legacy test) |
| 2026-12-10 | W4 (TB3, TB-R24..R38) built: `step` on `delegate_run` and `ask_person` (schema, host check, tool text), `plan_step` columns, link and host ticks in `task_board.rs` from delegation and request rows, `GET /v1/runs/{id}/status` (`run_status.rs`), openapi + SDK types + docs; `ask_person` approval card keeps `step` in its requested args so the resumed call keeps its digest (that was the when.6 park); scenario fixes: ask scenario reads host events on the asking run (`of: 1`), delegated scenario child is slow (shell sleep) so in-progress is readable | 4 new + 2 kept green locally | 3 (race on a fast child, wrong run index, lastTool.at column) |
| 2026-12-10 | W3 #402, W4 (TB3, R24-R38) #405 and W5 (TB4, R39-R47) #406 merged; TB3 and TB4 specs verified. Review fixes: App-key allowlist row for /status, route auth tests, queued line, step length cap; stream race (stamp run place before first event), per-frame credential check, bounded resume scan. Class A notes only (scope runs:write; App key /status read-only row; shared-App runs not streamed). `workflow_outbox` now has two nullable timestamp columns (`at` from TB3, `emitted_at` from TB4): tidy later. TB5 and TB6 specs approved (863d77b9); TB6 narrowed to the Haiku class | 7/7 TB3+TB4 scenarios green in CI | 3 |
| 2026-12-10 | TB5 (Squrell-App #99, TB-R48..R58) merged into App lane; spec status `built`: the closing pass on captured vamd JSON (fixtures were written from the serializers) is still open and goes on Roshan's Mac checks. Follow-up: vamd should mark a log-fold plan (the app now detects boards by `agentState`). TB6 part 1 (bench task set 0.5.0 and the two scenarios, TB-R59, VAM #410) merged; R60-R63 wait for the paid Haiku run (command in project files task-board/tb6-mac-command.md) | App: 7 Playwright + vitest green; VAM bench scenarios mock-proved | 2 |
