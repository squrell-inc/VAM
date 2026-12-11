---
feature: Background agents
code: BG
lane: background-agents (branch feat/background-agents, cut from feat/task-board)
phase: BG2
status: shipped
approved_by: coordinator for Roshan (owner), 2026-12-10 21:15Z, under Roshan's harness delegation (class A rows and BG3's class B app-scope rows included)
design: design/background-agents.md (§2 flow and states, §3 Data (`base_manifest` refreshed on Ask for changes, `run_id` the current background run), §4 review gate decisions, §5 Permissions and safety, §6 Failure paths, §8 BG2; Roshan chose Apply as a host step on 2026-12-10)
depends_on: [BG1]
tracker: .cursor/workstreams/background-agents.md
new_routes: []
changed_routes:
  - POST /v1/approvals/{id}/decide (additive: on a `background_review` gate, decision SUBMITTED with `response` `{choice: "changes", message}` is Ask for changes; no change to the body schema)
locked_decisions_relied_on:
  - Decision 12 / LW5: one live task per workspace (Space); the copy is its own Space, so the rule holds
  - Background agents design §5: nothing lands without the person; only the owner decides the gate; agents cannot decide it
  - BG1 requirements as built (PR #433): BG-R7 and R9 (how a background run starts and as whom), R8 (one job per call), R16 to R19 (Stop, failure, restart, review), R20 (host-fact card, 200-path cap, path escaping), R23 (the three-way table), R30 (revoked agent), R32 (events to the main thread's run), R34 (host ticks)
  - Task board TB-R31: host ticks keep `agent_state`; no new board state
  - Ledger rule N0: host records move linked steps; model text never decides
  - Memory plan: background agents read memory, never save it
---

# BG2: Ask for changes

Notes: read against VAM `claude/project-thread-zuf2un` `ea3b7423` (PR #433, BG1 complete). A review
gate is decided before the playbook path by `background::decide` (`background/review.rs:1068`),
called first in `api/decide.rs` `decide_as`; today it takes only APPROVED and REJECTED and refuses
SUBMITTED (BG-R21), and its `Decision` struct does not carry `response_json` yet (the route already
parses `response` for SUBMITTED, `api/mod.rs:2072`). The gate's id is `{run_id}/gate/background_review`
(`review.rs:481` `open_gate`), so a new run gets a new gate id. `open_gate` moves a job only from
`running`, sets `review_at` and the 7-day `expires_at`, writes `review_ready` and ticks the board.
Every end goes through `settle` (`review.rs:677`) and gate decisions through `end_gate`
(`review.rs:775`, variants Approved, Rejected, Expired). Apply's state step is `apply.rs:60`
`approve`; its revoked check is `owner_may_run` (`review.rs`) with the card note `applyRefused`.
The three-way compare is `vam_storage::three_way` (`three_way.rs:89`, paths outside `.vam/` and
`workspace/.vam/`) and `apply_changes` (`three_way.rs:164`) composes a file list from main plus
copy entries and reports file-versus-folder clashes. The copy's files are a manifest over shared
chunks (`manifest.rs:654` `copy_files_without_vam`, `manifest.rs:693` `compare_and_set_head`). A
thread's conversation is its log under `.vam/threads/<thread>/log/` in the Space's own files
(`thread_recorder.rs`), so a new run on the same thread sees the earlier turns only if the copy's
`.vam/` is kept. A job's run is started by the queue pass from `jobs_to_start` and
`prepare_start` (`background.rs:1008, 1034`; `api/delegate_start.rs:85` `start_backgrounds`), which
picks any `running` job whose `run_id` is a PENDING run with no session. A replay of the original
`background_start` call finds its job through `runs.idempotency_key` joined on the job's current
`run_id` (`background.rs:609` `replay_on`). The board tick is `task_board.rs:1128`
`on_background_state`.

How the message is delivered (design silent; chosen here): **a new run on the same background
thread**, recorded PENDING in the copy Space with source `background:<job_id>` and the message as
its user message, and started by the existing queue pass. This is the delegation report's pattern
(`delegation/report.rs:405` records a PENDING run on an existing thread) and needs no new starter:
`jobs_to_start` and `prepare_start` already start it once the job's `run_id` names it. A resume is
not possible: the background run has already ended (SUCCEEDED) when the gate is raised, and
`resume_run_after_gate` (`api/mod.rs:4564`) resumes only a parked run. An inbox QUEUE message
(`api/inbox.rs`) needs a live task to queue behind, and there is none.

Other choices where the design is silent (each listed in the requirements):

- The job goes `review` → `running` in one store step with the gate settled as SUBMITTED; `review_at`
  is cleared while it runs, and the next final reply raises a new gate with a fresh `review_at` and
  7-day expiry (unlike a conflict reopen, BG-R24, which keeps `review_at`).
- The fresh copy is main's latest saved files with every path the copy changed against its old base
  set to the copy's version or removed; on an overlap the copy's version wins and the path is listed
  to the agent; on a file-versus-folder clash the copy's path is kept and main's is left out and
  listed. The copy keeps its own `.vam/` and `workspace/.vam/` (its conversation and agent notes).
  `base_manifest` becomes the main HEAD the rebuild read.
- The rebuilt manifest is committed first; the copy's HEAD moves by compare-and-set in the start
  step, before the new run starts, so a crash never starts a run on the old files.
- No limit on rounds and no cap check at Ask: each round needs the owner's own decision, so an agent
  cannot loop it, and the job stays open, so the caps hold without a new check.
- The host line for the board step is new: `Step {n} in progress: changes asked` (BG-R50).
- A crash between the manifest commit and the HEAD move can leave an orphan rebuilt manifest; the
  existing sweep of unreferenced manifests removes it (BG-R45).
- A job in `applying` is answered with BG1's existing already-decided 409 (BG-R40); no new wording.
- No new event type: the Ask is a `vam.v1.background.record` host record with `state: "running"`;
  `review_ready` is reused at the next review.
- BG-R39 replaces the SUBMITTED half of BG-R21 (BG1, approved); AMENDED stays refused.
  `review_gate_takes_only_apply_or_discard` keeps refusing SUBMITTED without `choice: "changes"`
  (re-scoped, see Spec changes).

## Intent

When a background job comes back for review, the owner can send it back with a message instead of
applying or discarding it. vamd settles the review gate, rebuilds the copy from the main Space's
latest saved files with the job's own changes put back on top (the job's version wins where the
main Space changed the same file, and those files are named to the agent), and starts a new run on
the same background thread with the message, so the background agent carries on with its earlier
conversation. When it replies again, a new review gate lists the changes against the refreshed
base. This is also the way out of a conflict that BG1 refused to apply.

## Out of scope

- The app review card and its third button: BG3.
- `background_apply`, `background_discard` or any tool by which the primary agent presses a button.
- A cheaper model for the background run; a keep-one-side conflict picker; line-level merge; Undo
  apply; notifications on review ready.
- Showing the agent the main Space's version of an overlapping file (the copy cannot name the main
  Space, BG-R11).
- Any change to caps, delegation limits, the approvals store's approver check, turn commits, Stop or
  resume.

## Allowed routes

No new route. Ask for changes is the existing `POST /v1/approvals/{id}/decide` with decision 4
(SUBMITTED) and `response` `{choice: "changes", message}` on a gate of step `background_review`; the
body schema is unchanged (`response` is already an object of at most 16 KiB). The background
thread is read and stopped through the existing thread and stop routes. `docs/api/openapi.yaml`
describes the new use of `response` on `DecideApprovalRequest`.

## Requirements

### Taking the decision

**BG-R39.** WHEN a `background_review` gate is decided SUBMITTED THE SYSTEM SHALL take it as Ask for changes only when `response` is an object with exactly the keys `choice` = `"changes"` and `message`, a string of 1 byte to 8 KiB that is not whitespace only, and SHALL refuse any other SUBMITTED (and any AMENDED) as an invalid decision (400) with the gate left open and nothing recorded; the route's 16 KiB response cap is wider than the 8 KiB message, and vamd does not trim `message` (it is stored and passed on as sent).
Unit test: `review_gate_takes_changes_with_a_message` (new)
Status: met

**BG-R40.** WHEN Ask for changes is decided THE SYSTEM SHALL take it only from the job's owner (the store's existing approver check), without a standing rule, at the gate's current decision revision when one is sent, and only for a job in `review`, refusing a `failed` job with 409 (a state conflict) and "the background job failed, so only Discard is taken", the gate left open, and answering a job no longer in `review` (applying, applied, discarded, expired, or already sent back) as already decided (409).
Unit test: `ask_for_changes_only_in_review` (new)
Status: met

**BG-R41.** WHEN the owner may no longer run the job's agent (agent removed or access revoked) THE SYSTEM SHALL refuse Ask for changes with 403 and put the reason in BG1's `applyRefused` card field through `note_on_card` (as BG-R27 does for Apply), so the app shows Discard only, leave the gate open and still take REJECTED.
Unit test: `revoked_agent_job_takes_no_changes` (new)
Status: met

### The fresh copy

**BG-R42.** WHEN Ask for changes is taken THE SYSTEM SHALL build the copy's new file list from the main Space's HEAD read at that moment, outside `.vam/` and `workspace/.vam/`, with every path where the copy's HEAD differs from `base_manifest` set to the copy's version (or removed where the copy deleted it), and with the copy's own `.vam/` and `workspace/.vam/` entries taken from the copy's HEAD, never main's, writing no chunk.
Scenario: `asking-a-background-job-for-changes-continues-on-the-latest-files` (new); unit test `rebuild_copy_keeps_its_changes_over_latest_main` (new)
Status: met

**BG-R43.** WHEN a path was changed by both the copy and the main Space since `base_manifest` to different content (a BG-R23 conflict), or a file on one side where the other side needs a folder at that path, or the reverse, THE SYSTEM SHALL keep the copy's version, leave main's out of the fresh copy, and list the path as an overlap, at most 200 paths with the total count and escaped as BG-R20's paths.
Scenario: `asking-for-changes-clears-a-conflict-and-tells-the-agent` (new); unit test `rebuild_lists_overlaps_copy_wins` (new)
Status: met

**BG-R44.** WHEN the fresh copy is built THE SYSTEM SHALL, in one store step and only if the job is still `review`, set the job `running` with `base_manifest` = the main HEAD hash the rebuild read, `review_at`, `review_approval_id`, `changed_files` and `conflicts` cleared (`changed_files` then holds only the `rebuilding` key of BG-R45) and `run_id` = a new PENDING run on the job's background thread, keyed by the gate's id so a repeated decision makes no second run.
Scenario: `asking-a-background-job-for-changes-continues-on-the-latest-files` (new); unit test `ask_for_changes_moves_job_to_running_in_one_step` (new)
Status: met

**BG-R67.** WHEN the store step of BG-R44 has taken THE SYSTEM SHALL, in the same step, settle the gate as SUBMITTED by the owner with its notification resolved as acted and `vam.v1.hitl.decided` written, and answer the decision at once, and WHEN the step finds the job no longer in `review` SHALL settle nothing and answer as BG-R40 does.
Unit test: `ask_for_changes_settles_gate_and_answers` (new)
Status: met

**BG-R45.** WHEN a job is sent back for changes THE SYSTEM SHALL commit the rebuilt manifest under the copy Space before the store step, keep its hash and the main HEAD it was built from in the job's `changed_files` JSON under the key `rebuilding` (written by the store step, like BG1's `applying` key; no schema change), and in the start step move the copy's HEAD to that hash by compare-and-set from the HEAD the rebuild read before the run starts (a HEAD already there counts as moved, and any other HEAD fails the job as BG-R17 does) and then drop the key, so a crash leaves either the job in `review` with its files unchanged or the job `running` whose run starts only on the fresh files.
Unit test: `rebuilt_copy_head_moves_before_the_run_starts` (new)
Status: met

### The message and the run that carries on

**BG-R46.** WHEN the new run is recorded THE SYSTEM SHALL give it, as its only new user message on the background thread, the owner's message followed by a host note saying the files now start from the main Space's latest saved files with the job's changes kept and, when there are overlaps, naming each overlap path (BG-R43) as also changed in the main Space with the job's version kept, and SHALL not pass the main conversation.
Scenario: `asking-for-changes-clears-a-conflict-and-tells-the-agent` (new); unit test `changes_message_carries_host_note` (new)
Status: met

**BG-R47.** WHEN the new run starts THE SYSTEM SHALL start it through the existing queue pass as a run with source `background:<job_id>` on the same background thread and copy Space, with the request of the job's previous run (owner, agent, pinned version, model, budgets) and the earlier conversation of that thread, so BG-R9, R12, R13, R16 to R18, R30 and R35 hold for it and its final reply raises a new review gate (BG-R19) against the refreshed base with a fresh `review_at`, a fresh 7-day expiry and `vam.v1.background.review_ready` again; a sent-back run adds no new receipt line (BG1's start line is written once per job).
Scenario: `asking-a-background-job-for-changes-continues-on-the-latest-files` (new)
Status: met

**BG-R48.** WHEN the original `background_start` call is answered again after the job was sent back for changes THE SYSTEM SHALL return the same job and thread and make no second copy, thread or run (BG-R8 holds while `run_id` names a later run).
Unit test: `background_start_replay_after_changes_returns_same_job` (new)
Status: met

### Records and board

**BG-R49.** WHEN Ask for changes is taken THE SYSTEM SHALL write no new event type but one `vam.v1.background.record` host record to the run BG-R32 names, with `jobId`, `threadId`, `title`, `state: "running"`, `by` (the owner), `at`, `files` (the job's changed files kept), `overlaps` (count; an additive field, absent on BG1 records) and the line `Background job "<title>" sent back for changes by <user> at <at> (unix seconds): <n> files kept, <m> also changed in the main Space`, never the message, paths or file contents, and the main thread's `children` SHALL read the job's state `running`.
Scenario: `asking-a-background-job-for-changes-continues-on-the-latest-files` (new); unit test `ask_for_changes_writes_a_record_not_contents` (new)
Status: met

**BG-R50.** WHEN a linked job is sent back for changes THE SYSTEM SHALL move its step by host tick from `blocked` to `in_progress` with the line `Step {n} in progress: changes asked`, keeping `agent_state` (TB-R31), and the next review moves it back to `blocked` with `Step {n} blocked: Review ready` (BG-R34).
Scenario: `asking-a-background-job-for-changes-continues-on-the-latest-files` (new); unit test `asking_for_changes_moves_the_step_back` (new)
Status: met

**BG-R51.** WHEN BG2 ships THE SYSTEM SHALL document Ask for changes (`response` `{choice: "changes", message}` on a `background_review` gate, its refusals, the fresh copy and overlap rule, and the `record` with `state: "running"` and `overlaps`), and `RunStatus.spaceId` and `threadId` (sent by vamd, not yet in the file; BG3 reads them) in `openapi.yaml` (`DecideApprovalRequest.response`) and the approvals and events docs.
Check: docs CI
Status: met

## Scenarios (new)

- `asking-a-background-job-for-changes-continues-on-the-latest-files`: board of 2 steps; the Space
  holds `notes.txt`; `background_start {step: "2"}` approved; the background run writes `report.txt`
  and replies; meanwhile the main task changes `notes.txt`; gate pending, step 2 `blocked`; SUBMITTED
  `{choice: "changes", message: "Add a summary line"}`; job `running` (thread-info
  `children.0.state`), `background.record` with `state: running`, step 2 `in_progress`; a second run on
  the same background thread whose user message holds "Add a summary line" and whose mock reads the
  earlier reply in its context; that run sees the main task's `notes.txt` and its own `report.txt`,
  rewrites `report.txt` and replies; `review_ready` again, gate card lists `report.txt` only and no
  conflict; APPROVED; main Space has the new `notes.txt` and the final `report.txt`, `applied`.
- `asking-for-changes-clears-a-conflict-and-tells-the-agent`: as `a-background-job-that-conflicts-is-not-applied`
  up to the reopened gate with `shared.txt` as a conflict; SUBMITTED `{choice: "changes", message:
  "Keep both lines"}`; the second background run's user message names `shared.txt` as also changed in
  the main Space; it writes `shared.txt` and replies; the new gate lists `shared.txt` as changed and
  no conflict; APPROVED; main `shared.txt` holds the background run's content.

Unit-only refusals (no scenario): SUBMITTED without `choice: "changes"`, an empty or over-8-KiB
message, a failed job, a revoked agent (BG-R39 to R41).

Existing scenarios that must stay green: `a-background-job-comes-back-for-review-and-applies`,
`a-background-job-that-conflicts-is-not-applied`, `a-discarded-background-job-changes-nothing`,
`stopping-a-background-job-discards-it`, `a-background-job-waits-for-the-main-task-before-applying`,
`a-background-agent-cannot-start-another-or-delegate`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | BG-R45 | A | coordinator 2026-12-10 | | The rebuilt manifest hash and its source HEAD are kept in the job's `changed_files` JSON under `rebuilding` (no schema change) |
| 2026-12-10 | BG-R49 | A | coordinator 2026-12-10 | | `vam.v1.background.record` gains an additive `overlaps` count (absent on BG1 records) and the new "sent back for changes" line |
| 2026-12-10 | BG-R21 (BG1), BG-R39 | A | coordinator 2026-12-10 | | BG-R39 replaces BG-R21's SUBMITTED refusal; `review_gate_takes_only_apply_or_discard` is re-scoped to refuse SUBMITTED without `choice: "changes"` and AMENDED |
| 2026-12-11 | BG-R44 | A | Roshan (owner) 2026-12-11 09:20Z | #437 | Wording: `review_approval_id` is cleared with the other review fields, as built |
