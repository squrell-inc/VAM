---
feature: Background agents
code: BG
lane: background-agents (branch feat/background-agents, cut from feat/task-board)
phase: BG1
status: verified
approved_by: coordinator for Roshan (owner), 2026-12-10 13:08Z, under Roshan's harness delegation, class A details included; Roshan chose Apply as a host step (design question 1) on 2026-12-10
design: design/background-agents.md (§2 flow, states and apply table, §3 Data, §4 Interfaces, §5 Permissions and safety, §6 Failure paths, §8 BG1; questions 2 to 6 approved as recommended, question 1 open)
depends_on: [TB1, TB3, RR1]
tracker: .cursor/workstreams/background-agents.md (to be created at breakdown)
new_routes: []
changed_routes:
  - GET /v1/workspaces/{id}/threads/{thread} (additive: `origin.kind` value `background`; `children[]` entries for background jobs carry `kind` and `jobId`; `plan.items[].link.kind` value `background`)
  - GET /v1/workspaces/{id}/threads/{thread}/messages (additive: `plan.items[].link.kind` value `background`)
locked_decisions_relied_on:
  - Decision 12 / LW5: one live task per workspace (Space); Stop rolls the whole disk back; the copy is its own Space, so the rule holds
  - Primary agent: depth one (`may_hand_off`, the one source rule) and the delegation child-run start (`record_child`, queue behind a live task)
  - Task board TB requirements: `background` is a reserved assignee (TB-R4); host ticks keep `agent_state` (TB-R31); no new board state
  - Background agents scope (approved): 2 open per Space, 4 per person, unreviewed copies expire after 7 days
  - Ledger rule N0: host records move linked steps and record Apply and Discard; model text never decides
  - Memory plan: background agents read memory, never save it
---

# BG1: Start, review, apply

Notes: read against VAM `feat/task-board` `7caedeb` (design commit `087e6f6`). Delegation already
starts a child run in another Space (`delegation.rs:989` `record_child`), refuses hand-offs from
anything but a person or schedule run (`delegation.rs:331` `may_hand_off`, also read by
`memory_tool.rs:445`), and queues behind a live task through `api::inbox::holding_run_on`
(`api/inbox.rs:97`, starter `api/queue.rs`). Spaces and threads are the `spaces` and `threads`
tables (`spaces.rs:269, 286`); `OriginKind` is `person`, `sub_agent`, `schedule`, `request`
(`spaces.rs:162`), read out as `origin` and `children` by `api/threads.rs:615, 635`
(`delegation.rs:1861` `children_json`). Per-Space turn commits and Stop base are `turn_commit.rs`.
Files are a Drive9 HEAD over a `MerkleManifest` of files with chunks (`vam-storage/src/manifest.rs:57`,
`read_head`/`write_head` at 650, 664); snapshots go through `manager.rs:366`
`record_workspace_snapshot`. Gates are approvals of kind `gate` (`hitl.rs:19`
`APPROVAL_KIND_GATE`), decided by `POST /v1/approvals/{id}/decide` (`api/mod.rs:295`, which already
takes APPROVED, REJECTED, AMENDED and SUBMITTED), resumed by `resume_run_after_gate` and timed out
by `sweep_gate_timeouts` (`api/mod.rs:4558, 4570`) through `on_timeout`
(`workflow.rs:2102` `apply_gate_timeouts`). The board is `run_plans` with `link_kind`
(`task_board.rs:87`); `remember` is `memory_tool.rs:40`; the App switch `background` is on the
later list (`app_surface.rs:29`). Space erase is `app_retention.rs:324` `erase_space_rows`.

## Intent

The main agent can hand a long or side job to a background agent with `background_start`. After
the person approves, vamd makes a hidden copy of the Space whose files start from the main Space's
latest saved files, opens a background thread there and starts an ordinary run in its own VM; the
main agent carries on at once. When the background run reaches its final reply, vamd parks the job
on a review gate that lists the changed files and any conflicts. Apply writes the changes into the
main Space when it is free and has no conflicts; Discard drops the copy; seven days without an
answer expires it. The board step, events and the main thread follow the job from host facts only.

## Out of scope

- Ask for changes (`SUBMITTED {choice: "changes", message}`, fresh copy, same thread carries on):
  BG2.
- The app review card, "Background" badge and board label: BG3.
- `background_apply` and `background_discard` tools; a cheaper model named by policy; the App
  switch `background` for shared Apps; Undo apply; a keep-one-side conflict picker; line-level
  merge; notifications on review ready.
- Any change to delegation limits, the approvals store, turn commits, Stop or resume.

## Allowed routes

No new route. The review card is an existing approval of kind `gate`, decided through the existing
`POST /v1/approvals/{id}/decide` with no change to its body schema (BG1 uses only APPROVED and
REJECTED; `SUBMITTED` with `changes` is BG2). The background thread is read through the existing
thread routes and stopped through the existing stop route. The two reads above gain additive
values only; `docs/api/openapi.yaml` is updated for them.

## Requirements

### Starting a job

**BG-R1.** WHEN vamd builds the tool list for a run THE SYSTEM SHALL offer `background_start` as a built-in host tool with side effect "asks first" and input `title` (required, 1 to 120 chars), `message` (required, 1 byte to 8 KiB) and `step` (optional, at most 64 chars), in the advertised schema and the host call check.
Unit tests: `background_start_schema` (new), `call_check_background_start` (new)
Status: met

**BG-R2.** WHEN `background_start` is called with a missing, empty or over-long `title` or `message`, or a `step` over 64 chars, THE SYSTEM SHALL refuse it with the typed tool error `background_invalid` naming the limit, before any card, and record nothing.
Unit test: `background_start_input_limits` (new)
Status: met

**BG-R3.** WHEN `background_start` is called from a shared App's run or an App Space, or from a run that may not hand off (`may_hand_off` false: a background run, a delegated child, a report run), THE SYSTEM SHALL refuse it with the typed tool error `background_not_here`, before any card, and record nothing.
Scenario: `a-background-agent-cannot-start-another-or-delegate` (new), `a-background-job-in-an-app-space-is-refused` (new); unit test `delegated_child_cannot_start_background` (new)
Status: met

**BG-R4.** WHEN starting the job would give the main Space more than 2 open jobs or the owner more than 4 open jobs (open = `running`, `review`, `applying` or `failed`) THE SYSTEM SHALL refuse the call with the typed tool error `background_limit`, checked before the card and again in the same store transaction that records the job after approval.
Scenario: `a-background-start-that-is-denied-or-over-the-limit-starts-nothing` (new); unit test `background_caps_per_space_and_person` (new)
Status: met

**BG-R5.** WHEN an allowed `background_start` call passes its checks THE SYSTEM SHALL raise the normal approval card to the run's owner showing the title, the first 300 chars of the brief and the line that the files land only after review, and on a denial SHALL answer the tool result "not started" and record nothing.
Scenario: `a-background-start-that-is-denied-or-over-the-limit-starts-nothing` (new)
Status: met

**BG-R6.** WHEN the person approves the start THE SYSTEM SHALL, in one store transaction, insert a `background_jobs` row (`job_id` `bg_…`, state `running`, owner, agent, main Space, main thread, parent run, title, `plan_step`, `created_at`) and a copy Space row with `hidden_for_job` = `job_id` and the main Space's owner, agent and pinned agent version, and set `base_manifest` and the copy's Drive9 HEAD to the main Space's HEAD read at that moment.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new); unit test `copy_space_head_is_main_head` (new)
Status: met

**BG-R7.** WHEN the job is recorded THE SYSTEM SHALL open a background thread in the copy Space with `origin_kind` `background`, start a run there with source `background:<job_id>` and the brief as its only user message (the main conversation is not passed), store `copy_thread_id` and `run_id`, and answer the tool at once with `{status: "started", backgroundId, threadId}` without waiting for the run.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new; main agent replies before the background run ends)
Status: met

**BG-R8.** WHEN the same `background_start` call (same parent run and call id) is answered again after a resume or replay THE SYSTEM SHALL return the job it recorded and make no second copy, thread or run.
Unit test: `background_start_replay_starts_one_job` (new)
Status: met

**BG-R9.** WHEN the background run runs THE SYSTEM SHALL use the main run's owner, agent, pinned agent version, model and policy, run it in its own VM alongside the main Space's live task, and send its tool approvals to the same person with the card naming "Background: <title>".
Scenario: `a-background-job-comes-back-for-review-and-applies` (new; one tool approval in the background run)
Status: met

### The hidden copy Space

**BG-R10.** WHEN vamd starts THE SYSTEM SHALL have the table `background_jobs` with the design's columns (§3) and the nullable column `spaces.hidden_for_job TEXT`, added when missing.
Unit test: `background_jobs_table_and_hidden_column_added` (new)
Status: met

**BG-R11.** WHEN a Space has `hidden_for_job` set THE SYSTEM SHALL leave it out of every Space list and refuse, as not found, any run start or delegation that names it from a person or a run, while the owner's thread reads and stop route still work on its background thread by id.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new; Space list holds only the main Space); unit test `hidden_space_cannot_be_named` (new)
Status: met

**BG-R12.** WHEN a background run calls `delegate_run` THE SYSTEM SHALL refuse it with the existing `delegate_not_from_person` error and start nothing.
Scenario: `a-background-agent-cannot-start-another-or-delegate` (new)
Status: met

**BG-R13.** WHEN a background run reads memory THE SYSTEM SHALL serve the owner's personal memory and the main Space's memory (the copy Space reads as its main Space), and WHEN it calls `remember` SHALL refuse it with a tool error saying no person is present, saving nothing.
Unit tests: `background_run_reads_main_space_memory` (new), `remember_refused_in_background_run` (new)
Status: met

**BG-R14.** WHEN a job's copy is dropped THE SYSTEM SHALL remove the hidden Space row, its HEAD, snapshots, turn commits and threads, and leave the chunks to the existing garbage collector.
Unit test: `dropping_a_copy_removes_space_head_and_snapshots` (new)
Status: met

### The background thread

**BG-R15.** WHEN a background thread is read THE SYSTEM SHALL answer `origin` with `kind: "background"`, `fromSpaceId`, `fromThreadId` and `fromRunId` of the main thread, and the main thread's `children` SHALL list it with `kind: "background"`, `jobId`, its label, agent and the job state.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new); unit test `origin_kind_background_parses` (new)
Status: met

**BG-R38.** WHEN the main thread or its messages are read and a board step is linked to a job THE SYSTEM SHALL show that step with `link.kind: "background"` and `link.id` = `job_id`.
Unit test: `thread_read_shows_background_link` (new)
Status: met

**BG-R16.** WHEN the person stops the background thread's run THE SYSTEM SHALL set the job `discarded`, drop the copy (BG-R14), cancel any open review gate and leave the main Space unchanged.
Scenario: `stopping-a-background-job-discards-it` (new)
Status: met

**BG-R17.** WHEN the background run fails THE SYSTEM SHALL set the job `failed`, set `review_at`, and raise the review gate (BG-R19) with the line "The background job failed" and no file lists, on which only Discard is taken and APPROVED is refused with the gate left open.
Unit test: `failed_job_is_discard_only` (new)
Status: met

**BG-R18.** WHEN vamd restarts or the background run's VM crashes mid-job THE SYSTEM SHALL resume the background run from its last turn commit like any run and keep the job `running`.
Unit test: `background_job_survives_a_restart` (new)
Status: met

### The review gate

**BG-R19.** WHEN the background run reaches its final reply THE SYSTEM SHALL compute the changed files and conflicts (BG-R23) over paths outside `.vam/` and the guest's `workspace/.vam/`, and in one store step set the job `review` with `review_at`, `changed_files` and `conflicts`, and create an approval of kind `gate` with step id `background_review` on the background run, approver = owner, `on_timeout` = expire at `review_at` + 7 days, stored as `review_approval_id`.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new)
Status: met

**BG-R20.** WHEN vamd writes the review card THE SYSTEM SHALL fill it from host facts only: title, the background agent's final reply labelled as the agent's own words and cut to 4 KiB, changed files (path, added / changed / deleted, size) and conflicts (paths), each capped at 200 paths with the total count, and the expiry time, never file contents.
Unit tests: `review_card_fields_from_host_facts` (new), `review_card_caps_200_paths` (new)
Status: met

**BG-R21.** WHEN a `background_review` gate is decided THE SYSTEM SHALL take a decision only from the job's owner (the store's existing approver check), take only APPROVED (Apply) and REJECTED (Discard), refuse AMENDED and SUBMITTED as an invalid decision with the gate left open, never resume or restart the background run, and offer no agent tool that decides it.
Unit test: `review_gate_takes_only_apply_or_discard` (new)
Status: met

### Comparing files

**BG-R23.** WHEN the apply (or the review in BG-R19) compares files by content hash THE SYSTEM SHALL, per path outside `.vam/` and the guest's `workspace/.vam/`, keep main where the copy equals base, take the copy's version (or delete) where the copy changed, added or deleted and main equals base, keep main where both changed to the same content, and list a conflict where both changed differently (a delete on one side and a change on the other included); both sides deleting, or both adding the same content, is no conflict.
Unit test: `apply_three_way_table` (new)
Status: met

### Apply (host step, Roshan 2026-12-10)

Roshan chose Apply as a host step on 2026-12-10 (design question 1); Undo apply stays on the later list.

**BG-R22.** WHEN the owner decides APPROVED on a job in `review` THE SYSTEM SHALL set the job `applying`, answer the decision at once, and run the apply as a host step (no model call) only when the main Space has no live task, otherwise in the same pass that starts queued work once the Space frees.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new), `a-background-job-waits-for-the-main-task-before-applying` (new)
Status: met

**BG-R24.** WHEN the apply finds one or more conflicts THE SYSTEM SHALL write no file, set the job back to `review`, reopen the gate with the new changed-file and conflict lists, keep `review_at` and the 7-day expiry unchanged, and emit `vam.v1.background.review_ready` again.
Scenario: `a-background-job-that-conflicts-is-not-applied` (new)
Status: met

**BG-R25.** WHEN the apply writes files THE SYSTEM SHALL write the new manifest first, record the snapshot, and move the main Space's HEAD last only if it still equals the HEAD the apply read (recomputing otherwise), so a crash leaves the main Space either unchanged or fully applied and the job `applying`, which vamd retries on start.
Unit test: `apply_moves_head_last_and_retries` (new)
Status: met

**BG-R26.** WHEN the apply moves HEAD THE SYSTEM SHALL set the job `applied` with `decided_at`, write the host record in the main thread (BG-R36), emit `vam.v1.background.applied` with the files count, move the board step (BG-R34), and drop the copy (BG-R14); a later Stop on the main thread rolls back only to that later task's start, so it does not undo the apply.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new)
Status: met

**BG-R27.** WHEN the owner may no longer run the job's agent (agent removed or access revoked) THE SYSTEM SHALL refuse APPROVED on its review gate with the gate left open and the reason on the card, and still take REJECTED.
Unit test: `revoked_agent_job_can_only_be_discarded` (new)
Status: met

### Discard, expiry and erase

**BG-R28.** WHEN the owner decides REJECTED on a job in `review` or `failed` THE SYSTEM SHALL set the job `discarded` with `decided_at`, leave the main Space unchanged, drop the copy, write the host record in the main thread and emit `vam.v1.background.discarded`.
Scenario: `a-discarded-background-job-changes-nothing` (new)
Status: met

**BG-R29.** WHEN a review gate reaches 7 days from `review_at` with no decision THE SYSTEM SHALL, through the gate's `on_timeout` in `sweep_gate_timeouts`, set a job in `review` to `expired` (emitting `vam.v1.background.expired`) and a `failed` job to `discarded` (emitting `vam.v1.background.discarded`), drop the copy and write a notice in the main thread.
Unit test: `review_gate_expires_after_seven_days` (new)
Status: met

**BG-R30.** WHEN the background run's next permission check finds the owner may no longer run the job's agent THE SYSTEM SHALL stop the background run, set the job `discarded`, drop the copy and write a notice in the main thread.
Unit test: `revoked_agent_stops_a_running_job` (new)
Status: met

**BG-R31.** WHEN the main Space is erased THE SYSTEM SHALL erase its copy Spaces, their `background_jobs` rows and open review gates in the same erase.
Unit test: `erase_space_rows_removes_background_copies` (new)
Status: met

### Events, board and records

**BG-R32.** WHEN a job starts, becomes ready for review (or fails), is applied, discarded or expires THE SYSTEM SHALL append `vam.v1.background.started`, `.review_ready`, `.applied`, `.discarded` or `.expired` with `jobId`, `title`, `threadId`, `state` and counts only (never file contents or reply text) to the parent run's outbox while it lives, else to the latest run of the main thread, whether or not the main thread has ended.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new; expects started, review_ready, applied); unit test `background_events_carry_no_contents` (new)
Status: met

**BG-R33.** WHEN `background_start` names a `step` on the main thread's board THE SYSTEM SHALL set that step's `link_kind` `background`, `link_id` = `job_id`, `assignee` `background` and state `in_progress` with `plan.snapshot` and `plan.step` `by: "host"`, and WHEN the step is not on the board SHALL start the job unlinked and add the line `step "<id>" is not on the board, not linked` to the tool result.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new; step linked); unit test `background_start_unknown_step_goes_unlinked` (new)
Status: met

**BG-R34.** WHEN a linked job moves THE SYSTEM SHALL set its step by host tick directly from its current state, as TB3's host ticks do (keeping `agent_state`, TB-R31): start to `in_progress` with line `Step {n} started: background job`, review ready to `blocked` with `Step {n} blocked: Review ready`, applied to `completed` with `Step {n} done: background job applied`, and discarded, expired or failed to `canceled` with `Step {n} canceled: background job {discarded|expired|failed}`; a conflict reopen keeps `blocked`.
Unit test: `background_states_move_the_step` (new)
Status: met

**BG-R35.** WHEN a job starts THE SYSTEM SHALL add one line to the main run's receipt (title, job id), and the background run SHALL keep its own receipt.
Unit test: `receipt_lists_background_jobs` (new)
Status: met

**BG-R36.** WHEN a job is applied, discarded or expires THE SYSTEM SHALL write a host record in the main thread with who decided (or "expired"), when, the job title and the files count, never file contents.
Scenario: `a-background-job-comes-back-for-review-and-applies` (new), `a-discarded-background-job-changes-nothing` (new)
Status: met

**BG-R37.** WHEN BG1 ships THE SYSTEM SHALL document `background_start`, the review gate, the five events, the `background` origin and link kinds and the hidden copy Space (`openapi.yaml`, agent tools, approvals and events docs).
Check: docs CI
Status: met

## Scenarios (new)

- `a-background-job-comes-back-for-review-and-applies`: board of 2 steps; `background_start {step: "2"}` approved; tool answers `started`, main agent replies; Space list shows only the main Space; background run asks one tool approval ("Background: …"), writes a file, replies; `review_ready` event, gate card lists the file, step 2 `blocked`; APPROVED; file in the main Space, host record, `applied` event, step 2 `completed`.
- `a-background-start-that-is-denied-or-over-the-limit-starts-nothing`: card denied; tool result "not started"; no job, no Space, no thread. Then two jobs open; the third call answers `background_limit`; no card.
- `a-background-agent-cannot-start-another-or-delegate`: background run calls `background_start` (`background_not_here`) and `delegate_run` (`delegate_not_from_person`).
- `a-background-job-in-an-app-space-is-refused`: shared App run calls `background_start`; `background_not_here`.
- `stopping-a-background-job-discards-it`: Stop on the background thread; job `discarded`, main files unchanged.
- `a-discarded-background-job-changes-nothing`: REJECTED; main files unchanged, `discarded` event, host record.
- `a-background-job-waits-for-the-main-task-before-applying`: APPROVED while the main Space has a live task; job `applying`; applied when the task ends.
- `a-background-job-that-conflicts-is-not-applied`: main and copy change the same file differently; APPROVED; nothing written, gate open with the conflict.

Existing scenarios that must stay green: `a-delegated-agent-cannot-delegate-again`,
`a-delegation-to-a-busy-space-waits-its-turn`, `a-delegated-step-ticks-itself-off`,
`a-hand-off-to-an-unknown-step-goes-ahead`, `deleting-a-space-erases-it-at-once`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | BG-R1, BG-R2 | A | coordinator 2026-12-10 | — | Typed error `background_invalid` and limits title ≥ 1, message ≥ 1 byte, step ≤ 64 chars, as `delegate_invalid` and TB3's step cap |
| 2026-12-10 | BG-R3, BG-R4 | A | coordinator 2026-12-10 | — | `background_not_here` and caps checked before the card (caps again at record) so no pointless card; design flow drew checks after approval |
| 2026-12-10 | BG-R7, BG-R8 | A | coordinator 2026-12-10 | — | Run source `background:<job_id>` reuses `may_hand_off` for depth one; replay of the same call returns the same job, as `record_child` |
| 2026-12-10 | BG-R11, BG-R14, BG-R16 | A | coordinator 2026-12-10 | — | Hidden Space answers not found when named; drop also removes its turn commits and threads; Stop also cancels an open review gate |
| 2026-12-10 | BG-R17, BG-R32 | A | coordinator 2026-12-10 | — | A failed job raises a Discard-only gate and emits `review_ready` with `state: failed` (no separate failed event); at 7 days it becomes `discarded` |
| 2026-12-10 | BG-R24, BG-R25 | A | coordinator 2026-12-10 | — | Reopen keeps `review_at`; HEAD moves by compare-and-set, recomputed if main moved |
| 2026-12-10 | BG-R32 | A | coordinator 2026-12-10 | — | Events go to the latest run of the main thread when the parent run has ended, as TB-R31 |
| 2026-12-10 | BG-R4, BG-R5 | A | coordinator 2026-12-10 | #419 | W0 merged the scenarios `a-denied-background-start-starts-nothing` and `a-third-background-job-in-a-space-is-refused` into `a-background-start-that-is-denied-or-over-the-limit-starts-nothing` (one world, a denial then a cap); R4 and R5 name it |
| 2026-12-10 | BG-R6 | A | coordinator 2026-12-10 | #419 | The copy's HEAD is the main HEAD's files without `.vam/`, re-committed over the same chunks under the copy's id (tracker open question 4), and the copy's files are written before the store transaction (a crash between the two leaves a tree with no row, which the start sweep removes); `base_manifest` is the main HEAD hash. The host keeps the start-time caller in an internal column of `background_jobs` for the second check, as `delegations` does |
| 2026-12-10 | BG-R2, BG-R3, BG-R4, BG-R7 | A | coordinator 2026-12-10 | #422 | W1's small extras: a title with control characters and a whitespace-only message are refused with `background_invalid`; the title and step are trimmed; two more typed errors, `background_unchecked` (the call reached the record step without its check) and `background_call_id_missing` (no call id to tell a repeat from a new call); the tool answer carries one extra key, `note` (the background agent works in its own thread and its changes land only after review), beside `status`, `backgroundId` and `threadId`; `background_start` is in `OWN_TOOLS` beside `delegate_run`; and the App-space scenario sets the agent preset first because the default `answer` preset does not offer ask tools (the refusal still holds) |
| 2026-12-10 | BG-R28, BG-R29, BG-R30, BG-R32, BG-R36 | B | Roshan 2026-12-10 (coordinator recommended) | #422 | Host record is a sixth outbox event `vam.v1.background.record` {jobId, threadId, title, state, by, at, files, line}, no paths or contents; inside the approved "status and background events" group |
| 2026-12-10 | BG-R30 | A | Roshan 2026-12-10 | #422 | Typed error `background_revoked` when the owner may no longer run the job's agent |
| 2026-12-10 | BG-R16 | A | Roshan 2026-12-10 | #422 | Stop on a job in review or failed (run already ended) discards it and cancels its gate |
| 2026-12-10 | — | A | Roshan 2026-12-10 | #422 | e2e harness `wait-run` follows a run's events from cursor 0; one mock rule in `a-discarded-background-job-changes-nothing` matches the resume message; no scenario `then` changed |
| 2026-12-10 | BG-R20, BG-R14 | A | Roshan 2026-12-10 | #422 | Review card and stored lists escape control characters in paths and cap each at 256 chars; the orphan sweep removes only copy trees marked by the copy step |
| 2026-12-10 | — (scenario) | B | Roshan 2026-12-10 | #433 | `a-background-job-that-conflicts-is-not-applied` `then.2` reads `review_ready` from run 1 (the main thread's run, where R32 puts it), not run 0 (the seed run) |
| 2026-12-10 | BG-R19, BG-R23 | A | Roshan 2026-12-10 | #433 | "Outside `.vam/`" also excludes the guest's `workspace/.vam/` (agent notes every run writes); without it every job conflicted |
| 2026-12-10 | BG-R26, BG-R32 | A | Roshan 2026-12-10 | #433 | `applied` payload is `{jobId, title, threadId, state, files}` |
| 2026-12-10 | BG-R27 | A | Roshan 2026-12-10 | #433 | A refused Apply for a revoked agent answers 403 with the reason on the card (`applyRefused`) |
| 2026-12-10 | BG-R25 | A | Roshan 2026-12-10 | #433 | The apply intent is kept inside the job's `changed_files` JSON (key `applying`); no schema change |
| 2026-12-10 | BG-R24 | A | Roshan 2026-12-10 | #433 | A file-versus-folder clash, like other changes that cannot be written, reopens the gate as a conflict |
| 2026-12-10 | BG-R22, BG-R25 | A | coordinator 2026-12-10 | #433 | Tuning: apply reservation TTL 120 s, retry throttle 30 s per job, up to 3 recompute rounds |
