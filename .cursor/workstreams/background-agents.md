# Workstream: Background agents (harness lane 7)

```yaml
status: active
slug: background-agents
current_phase: BG1 verified (#416 #419 #422 #433); BG2 verified (#435); BG3 verified (Squrell-App #103); lane ready for release
design_docs:
  - design/background-agents.md
  - spec/features/background-agents/
```

## Goal

The main agent hands a long or side job to a background agent with `background_start`. With the
person's approval, vamd makes a hidden copy Space from the main Space's latest saved files and
starts an ordinary run there in its own VM. When the run gives its final reply, the job waits on a
review gate that lists the changed files and any conflicts. Apply writes the changes into the main
Space when that Space is free and nothing conflicts. Discard, Stop or 7 days without an answer drop
the copy. The board step, the events and the main thread follow the job from host facts only.
Branch `feat/background-agents` (VAM; later Squrell-App for BG3).

## Out of scope

Ask for changes (BG2); the app review card, badge and board label (BG3); `background_apply` and
`background_discard` tools; a cheaper policy model; the App switch `background`; Undo apply; a
conflict picker; line-level merge; notifications on review ready. See design §8.

## Locked decisions

Do not re-litigate without editing this list.

1. A copy is its own hidden Space (`spaces.hidden_for_job`), so the one-live-task rule, turn commits, Stop and resume stay the same per Space (decision 12, LW5).
2. No new route. The review card is an approval of kind `gate` with step id `background_review`, decided through `POST /v1/approvals/{id}/decide` (design Q2).
3. In BG1 a conflict refuses Apply and lists the files. No picker (design Q3).
4. Review shows on the board as `blocked` with the host line "Review ready". No new board state (design Q4, TB-R4, TB-R31).
5. The background run uses the main run's owner, agent, pinned version, model and policy (design Q5). Every start asks the person first (design Q6).
6. Depth one: run source `background:<job_id>` makes `may_hand_off` false. Background runs read memory and never save it.
7. Host records alone move the linked step and record Apply and Discard (ledger rule N0). Model text never decides.
8. Caps: 2 open jobs per main Space and 4 per person (open means `running`, `review`, `applying` or `failed`). An unreviewed copy expires after 7 days.
9. VAM commits carry only Roshan's Signed-off-by, with no AI trailers.

## Phases

| Phase | Spec | Status |
|---|---|---|
| BG1 Start, review, apply | `1-start-review-apply.md` (BG-R1..R38) | verified (W0 #416, W1 #419, W2 #422, W3 #433) |
| BG2 Ask for changes | `2-ask-for-changes.md` (BG-R39..R51, R67) | verified (#435, merge 46941b8) |
| BG3 App review card | `3-app-review-card.md` (BG-R52..R66) | verified (Squrell-App #103, merge bb0be07) |

### BG1 wave plan (draft 2026-12-10)

Read against `feat/background-agents` `7f475140`. Facts from the code map that shape the waves:

- `delegate_run` is the template. Shape and limit checks are in `delegation.rs` (`check_with_limit`), the replay is the run idempotency key, and the record step is `record_child` (one transaction that also links the step with `task_board::link_in_tx`). The child is started by `api/delegate_start.rs` `start_children` inside the queue pass (`api/queue.rs`). End states arrive through `delegation::on_run_state`, which `catalog.rs` calls at lines 2285 and 2345.
- "Refuse before the card, then a locked card with no Always" already exists for `ask_person`: `security.rs` `gate_ask_person` (about line 2735). `background_start` copies that pattern. The guest schema is in `vam-runtime/src/skills.rs` (a VM path, so `lane=yes`). The host catalog entry goes in `manager.rs` (about line 1427), and `session_targets.rs` `PLAYBOOK_CONTROL_TOOLS` gives it a `builtin:` target.
- Today every decided gate resumes its parked run (`api/decide.rs` `decide_as` → `claim_parked_run` → `resume_run_after_gate`). Gate timeouts read `on_timeout` from the run's playbook (`workflow.rs` `apply_gate_timeouts` → `gate_on_timeout_label`). A background run has no playbook, so the `background_review` gate needs its own branch in both places, or it would resume the run or fall to `expire_stale_approvals`.
- Drive9 keeps manifests per workspace (`vam-storage` `Drive9Layout::manifest_path(workspace_id, hash)`) and chunks shared. A copy therefore re-commits the main manifest's file list under the copy's id, over the same chunks. Thread logs are files under `.vam/threads/`, so the copy must leave out `.vam/` or the main conversation lands in the copy (open question 4).
- `remember` in a run with a non-empty `run_source` is already refused by the memory broker (`brokers/vam-memory/src/gate.rs` `locked_gate`: "no person is present"). BG-R13 only needs the copy Space to read as its main Space in `caller_context.rs`.
- Stop ends a run FAILED with reason `stopped` (`api/stop.rs`). The end hook must tell Stop apart from a failure.

**Scenario delta** (9 spec scenarios merged to 8)

| Scenario | Change | Requirement ids | Needs Apply | Turns green in |
|---|---|---|---|---|
| `a-background-start-that-is-denied-or-over-the-limit-starts-nothing` | new; merges spec `a-denied-background-start-starts-nothing` and `a-third-background-job-in-a-space-is-refused`: deny one card (tool says not started; no job, Space or thread), approve two, the third call answers `background_limit` with no card | R4, R5 | no | W1 |
| `a-background-agent-cannot-start-another-or-delegate` | new | R3, R12 | no | W1 |
| `a-background-job-in-an-app-space-is-refused` | new | R3 | no | W1 |
| `a-discarded-background-job-changes-nothing` | new; carries the whole start-to-review walk so it is proven without Apply: step 2 linked, tool answers `started`, Space list holds only the main Space, one "Background: …" tool approval, review card lists the file, step 2 `blocked`, REJECTED, main files unchanged, `discarded` event, host record, step 2 `canceled` | R6, R7, R9, R11, R15, R19, R20, R28, R32, R33, R34, R36 | no | W2 |
| `stopping-a-background-job-discards-it` | new | R14, R16 | no | W2 |
| `a-background-job-comes-back-for-review-and-applies` | new (as spec) | R7, R19, R22, R26, R32, R33, R34, R36 | yes | W3 |
| `a-background-job-waits-for-the-main-task-before-applying` | new | R22 | yes | W3 |
| `a-background-job-that-conflicts-is-not-applied` | new | R23 at apply, R24 | yes | W3 |

Kept green: `a-delegated-agent-cannot-delegate-again`, `a-delegation-to-a-busy-space-waits-its-turn`,
`a-delegated-step-ticks-itself-off`, `a-hand-off-to-an-unknown-step-goes-ahead`,
`deleting-a-space-erases-it-at-once`, `space-erase-removes-the-board`, `gate-left-open-shows-until-it-times-out`,
`gate-decided-finishes-the-run`, `stop-denies-a-pending-approval`.

**Items** (prefix BG-1; the new module is `crates/vam-orchestrator/src/background.rs`, or `background/` if it grows)

- [ ] `BG-1.0` (W0) Write the 8 scenarios as `pending`, red for the right reason (class `product`, at the step BG1 adds), plus their world pieces: an agent that plans and starts a background job (shell, write_file under `ask`, todo_write, delegate_run opted in). Scenario files carry no requirement ids. Runner (test-only, no behaviour): `approve` and `deny` cannot pick a gate today (`vam-e2e` `engine.rs` `pending_approvals` filters out `APPROVAL_KIND_GATE`), so add `approve: { gate: background_review }` and `deny: { gate: … }`, which decide APPROVED or REJECTED on the newest pending gate with that step id across the scenario's runs. Files: `e2e/scenarios/`, `e2e/world/`, `crates/vam-e2e/src/{scenario,engine,check}.rs`. Spec text: one class A note renames the two merged scenario ids in R3 to R5 (open question 6).
- [x] `BG-1.1` (W1) Tables. R10. Add `background_jobs` (design §3 columns) and `spaces.hidden_for_job TEXT`, added when missing. Files: `background.rs`, schema init in `workflow.rs` (next to line 714), `spaces.rs` `add_column_if_missing`. Test: `background_jobs_table_and_hidden_column_added`.
- [x] `BG-1.2` (W1) Offer and schema. R1. Add `background_start_tool_spec` (title 1-120, message up to 8 KiB, step up to 64) in the guest, a host catalog entry (`MutableExternal`), a `builtin:background_start` target, `host_tools.rs` dispatch next to `delegate_run`, and the name in the `app_surface.rs` tool list. Files: `vam-runtime/src/skills.rs`, `manager.rs`, `session_targets.rs`, `host_tools.rs`, `app_surface.rs`. Tests: `background_start_schema`, `call_check_background_start`.
- [x] `BG-1.3` (W1) Checks before the card, and the card. R2, R3, R4 (first check), R5. Add `gate_background_start` in `security.rs`, modelled on `gate_ask_person`. It refuses with no card and records nothing: `background_invalid` names the limit; `background_not_here` covers a shared App run or Space and `may_hand_off` false; `background_limit` counts open jobs per Space and per person. The card is locked with no Always and shows the title, the first 300 chars and "the files land only after review". The one-time grant is spent on sight. A denial answers "not started". Files: `security.rs`, `background.rs`. Tests: `background_start_input_limits`, `delegated_child_cannot_start_background`, `background_caps_per_space_and_person`.
- [x] `BG-1.4` (W1) Record and start. R4 (second check), R6, R7, R8. `background::run`: a replay (same parent run and call id) returns the recorded job. One transaction re-checks the caps and inserts the job row, the copy Space row (`hidden_for_job`, owner, agent, pinned version), the `background` thread and a PENDING run with source `background:<job_id>` (new `RunSource::Background`) whose only user message is the brief, plus the board link (BG-1.7) and the `started` event. The copy's Drive9 files come from a new `vam-storage` helper that re-commits the main HEAD manifest's files under the copy's id, without `.vam/`, and writes the copy HEAD. `base_manifest` is the main hash. A copy tree left without a row after a failed transaction is removed by the storage sweep, and one left by a crash between the files and the transaction by `background::sweep_orphan_copies` at start (W2). The run starts from the queue pass (`start_backgrounds` next to `start_children`). The tool answers `{status: "started", backgroundId, threadId}` at once. Files: `background.rs`, `api/run_start.rs`, `api/delegate_start.rs`, `api/queue.rs`, `spaces.rs`, `vam-storage/src/manifest.rs`. Tests: `copy_space_head_is_main_head`, `background_start_replay_starts_one_job`.
- [x] `BG-1.5` (W1) Hidden Space. R11. Every Space list (`spaces.rs` `list_spaces`, `default_space_ids` and the other `FROM spaces` list reads) gains `hidden_for_job IS NULL`. `resolve_place` and `space_for_route` answer not found for a hidden Space unless the run source is that job's own. Delegation's `known_target_space` gets the same rule. Thread reads and Stop by id still work. Files: `spaces.rs`, `api/run_start.rs`, `api/spaces.rs`, `delegation.rs`. Test: `hidden_space_cannot_be_named`.
- [x] `BG-1.6` (W1) The background run's rights. R9, R12, R13, R18. The child spec copies the main run's owner, agent, pinned version, model and policy. Tool approval cards of a `background:` run start with "Background: <title>" (the approval message in `workflow.rs`, about line 983). `delegate_run` is already refused by `may_hand_off`, so a test proves it. The `space` memory scope reads the main Space for a hidden copy (`caller_context.rs`), and the broker already refuses `remember` (a test proves it). Restart resumes like any run. Files: `workflow.rs`, `caller_context.rs`, `background.rs`. Tests: `background_run_reads_main_space_memory`, `remember_refused_in_background_run`, `background_job_survives_a_restart`.
- [x] `BG-1.7` (W1) Origin, children, link, receipt. R15, R33, R34 (start line), R35, R38, R32 (`started` only). Add `OriginKind::Background` with its parse and `create_background_thread_in`. `origin_json` answers `fromSpaceId`, `fromThreadId` and `fromRunId`. `children_json` adds `{kind: "background", jobId, spaceId, threadId, label, agentUrn, agentLabel, state}`. Add `LINK_BACKGROUND` and a `link_in_tx` variant with assignee `background` and the line `Step {n} started: background job`; an unknown step answers the not-linked line. `vam.v1.background.started` goes to the parent run's outbox in the record transaction. The receipt gets a `BackgroundFacts` line (title, job id). Files: `spaces.rs`, `delegation.rs`, `api/threads.rs`, `task_board.rs`, `receipt.rs`, `background.rs`. Tests: `origin_kind_background_parses`, `thread_read_shows_background_link`, `background_start_unknown_step_goes_unlinked`, `receipt_lists_background_jobs`.
- [x] `BG-1.8` (W2) Three-way compare. R23. A pure `vam-storage` function over base, copy and main manifests compares each path's chunk list, ignores `.vam/`, and returns changes (added, changed or deleted, with size) and conflicts per design §2. W3 uses it as is. Files: `vam-storage/src/manifest.rs` (or a new `three_way.rs`). Test: `apply_three_way_table`.
- [x] `BG-1.9` (W2) Review gate. R17, R19, R20. `background::on_run_state` sits next to `delegation::on_run_state` (`catalog.rs` 2285, 2345). SUCCEEDED computes the compare and, in one step, sets `review` with `review_at` and the lists and inserts a `gate` approval with step id `background_review` on the background run (approver = owner, `expires_at` = `review_at` + 7 days, notification record). It stores `review_approval_id`. The card is built only from host facts: the final reply cut to 4 KiB and labelled as the agent's own words, up to 200 paths with counts, and the expiry. A FAILED run that was not stopped gives `failed` and a Discard-only card. Files: `background.rs`, `catalog.rs`, `workflow.rs` (a gate insert next to the playbook one at about line 4618). Tests: `review_card_fields_from_host_facts`, `review_card_caps_200_paths`, `failed_job_is_discard_only`.
- [x] `BG-1.10` (W2) Deciding, Discard, Stop. R14, R16, R21, R27 (REJECTED half), R28. In `api/decide.rs`, a `background_review` gate is checked before anything is recorded: AMENDED and SUBMITTED are invalid and leave the gate open. The gate never claims or resumes the run and goes to `background::decide`. REJECTED sets `discarded` and `decided_at`, drops the copy, writes the host record and emits `discarded`. APPROVED is refused with the gate left open until W3 (open question 7). Dropping a copy runs `erase_space_rows(copy)`, removes its snapshots and turn commits, and calls `remove_space_tree`. Stop on a running background thread gives `discarded` through the end hook (reason `stopped`). Stop on a background thread whose job is in review or failed discards the job and cancels the gate (open question 10). Files: `api/decide.rs`, `background.rs`, `api/stop.rs`, `app_retention.rs`. Tests: `review_gate_takes_only_apply_or_discard`, `dropping_a_copy_removes_space_head_and_snapshots`.
- [x] `BG-1.11` (W2) Expiry, revoke, erase. R29, R30, R31. `apply_gate_timeouts` sends a `background_review` gate to `background::on_review_timeout` before the playbook lookup: `review` becomes `expired` and `failed` becomes `discarded`, the copy is dropped and a notice is written, and nothing resumes. `expire_stale_approvals` skips these gates. In `security.rs`, a `background:` run's tool check re-reads `agent_usable`; when that is false it denies, stops the run, sets `discarded` and writes a notice. `erase_space_rows(main)` erases its copies, their job rows and open gates in the same transaction, and the copies' trees go too. Files: `workflow.rs`, `api/mod.rs` `sweep_gate_timeouts`, `security.rs`, `app_retention.rs`. Tests: `review_gate_expires_after_seven_days`, `revoked_agent_stops_a_running_job`, `erase_space_rows_removes_background_copies`.
- [x] `BG-1.12` (W2) Events, board moves, host records. R32, R34, R36. The `review_ready` (with `state: failed` for a failed run), `discarded` and `expired` events carry ids, title, state and counts only. They go to the parent run while it lives, else to the latest run of the main thread (as `task_board::tick_run`). `task_board::on_background_state` moves the linked step: review gives `blocked` "Review ready"; discarded, expired or failed give `canceled`. The host record is a host-written line on that same run, in the same form as the board's step lines; no new jig in BG1 (open question 5). Files: `background.rs`, `task_board.rs`, `outbox.rs`. Tests: `background_events_carry_no_contents`, `background_states_move_the_step`.
- [x] `BG-1.13` (W2) Docs. R37 (non-Apply parts). `openapi.yaml`: origin kind `background` (about line 7374), the `children[]` `kind` and `jobId`, and `link.kind` `background` (about line 5355). Also the agent tools page (`runtime/tools.md`), approvals and gates (`runtime/workflow.md`), the event catalog (`telemetry/event-catalog.md`) and the hidden copy Space. Apply is described as not built until W3. Check: docs CI.
- [x] `BG-1.14` (W3) Apply. R22, R24, R25, R26, R27 (APPROVED half), R37 (Apply docs). APPROVED sets `applying` and answers at once. The queue pass (`api/queue.rs`) applies when the main Space has no live task and no reservation, holding the reservation while it writes (open question 11). It re-runs the compare. On a conflict it writes nothing, sets the job back to `review`, opens a new gate with the same `review_at` expiry and emits `review_ready` again. Otherwise it commits the main manifest, records the snapshot (`manager.rs` `record_workspace_snapshot`) and moves HEAD last only if it still equals the HEAD it read (a new `vam-storage` compare-and-set; it recomputes when main moved). Jobs left `applying` are retried on start. `applied` brings the host record, the `applied` event with the files count, step `completed` and the copy dropped. For a revoked agent, APPROVED is refused with the reason on the card. Files: `background.rs`, `api/decide.rs`, `api/queue.rs`, `manager.rs`, `vam-storage/src/manifest.rs`, docs. Tests: `apply_moves_head_last_and_retries`, `revoked_agent_job_can_only_be_discarded`. If Roshan picks the model turn, this item is rewritten after the spec's Apply section.

**Waves**

| Wave | Items | Model | Budget | Lane (VM path) | CI: | Depends on |
|---|---|---|---|---|---|---|
| W0 | BG-1.0: 8 scenarios `pending`, world pieces, runner gate pick | Sonnet 5.5 low | 60 min | no | `CI: scenarios=a-background-start-that-is-denied-or-over-the-limit-starts-nothing,a-background-agent-cannot-start-another-or-delegate,a-background-job-in-an-app-space-is-refused,a-discarded-background-job-changes-nothing,stopping-a-background-job-discards-it,a-background-job-comes-back-for-review-and-applies,a-background-job-waits-for-the-main-task-before-applying,a-background-job-that-conflicts-is-not-applied` (all red, right reason); tests `cargo test -p vam-e2e` | — |
| W1 | BG-1.1 to BG-1.7: tables, tool and guest schema, gate before the card, record and start with the copy, hidden Space, run rights and memory, origin, children, link, `started`, receipt | Sonnet 5.5 high (security gate and Cedar path, caps re-checked in the store transaction, Drive9 copy) | 4 h | yes (guest schema in `vam-runtime`) | `CI: scenarios=a-background-start-that-is-denied-or-over-the-limit-starts-nothing,a-background-agent-cannot-start-another-or-delegate,a-background-job-in-an-app-space-is-refused,a-delegated-agent-cannot-delegate-again,a-delegation-to-a-busy-space-waits-its-turn,a-delegated-step-ticks-itself-off,a-hand-off-to-an-unknown-step-goes-ahead tests=workspace lane=yes`; unit: the 16 W1 tests named in BG-1.1 to BG-1.7 | W0 |
| W2 | BG-1.8 to BG-1.13: compare, review gate, decide, Discard, Stop, expiry, revoke, erase, events, board moves, host records, docs | Sonnet 5.5 high (gate decide and timeout paths, revoke check in `security.rs`, erase in one transaction) | 4 h | no | `CI: scenarios=a-discarded-background-job-changes-nothing,stopping-a-background-job-discards-it,deleting-a-space-erases-it-at-once,space-erase-removes-the-board,gate-left-open-shows-until-it-times-out,gate-decided-finishes-the-run,stop-denies-a-pending-approval,a-delegated-step-ticks-itself-off tests=workspace`; unit: the 11 W2 tests named in BG-1.8 to BG-1.12 | W1 |
| W3 | BG-1.14: Apply | Sonnet 5.5 high (HEAD compare-and-set, apply against a live Space, crash retry) | 3 h | no | `CI: scenarios=a-background-job-comes-back-for-review-and-applies,a-background-job-waits-for-the-main-task-before-applying,a-background-job-that-conflicts-is-not-applied,a-discarded-background-job-changes-nothing,a-delegation-to-a-busy-space-waits-its-turn tests=workspace`; unit `apply_moves_head_last_and_retries`, `revoked_agent_job_can_only_be_discarded` | W2 |

No two waves can run in parallel. W1 builds the job row, the copy and the run that W2's gate sits
on, and W3 decides W2's gate. W0 merges first; its scenarios are what the W1 to W3 `CI:` lines
name. W0 to W2 can run now. Only W3 waits for Q1, and its plan-only first turn can be written
during W2. `vam-spec` (the jig in W2) and the guest crate (W1) force workspace tests, so
`tests=workspace` is on W1 to W3. Reviewer: Sonnet 5.5 high on W1 to W3, low on W0. One PR per
wave into `feat/background-agents`, merged with a merge commit on green CI and spec review
(standing approval).

**Open questions (defaults)**

1. Q1, for Roshan: Apply as a host step or a model turn? Only W3 waits. Default: host step (design recommendation).
2. Offer: `background_start` is in every run's tool list and is decided like any built-in (a deny rule removes it), but it always asks with a locked card and no Always. There is no opt-in rule as `delegate_run` has. Background and child runs see it too, so the call itself answers `background_not_here` (R3). Default: yes.
3. Shared Apps: the App surface would deny the call through Cedar before the gate runs. "App Space" means a shared App's Space; personal-App Spaces are allowed. Default: the App surface denial for `background_start` carries `background_not_here`, so the tool result is the same.
4. The copy leaves out `.vam/` (main thread logs, board notes); the background thread writes its own. The copy HEAD is a new manifest with the copy's id over the same chunks, and `base_manifest` keeps the main hash. Default: yes, with a class A note on R6.
5. Host record (R36) form: a host-written line like the board's step lines, no new jig. A `vam.background` host card (like `vam.delegation`) is left to BG3 with the app card, since a new jig is new surface. Default: line only (coordinator 2026-12-10).
6. Merge the deny and third-job scenarios into one, and let the discard scenario carry the start-to-review walk so W2 proves it without Apply. Default: yes, with a class A note on the scenario lines of R3 to R5.
7. APPROVED on a review gate before W3 lands: refused as an invalid decision with the gate left open. Default: yes; W3 replaces it.
8. RR1 (parallel VMs) is not tracked in this repo. Process-mode scenarios already run the background run in its own process. Default: build now; two VMs at once on the microVM lane are checked once RR1 is on the lane.
9. Thread `children[]`: only background entries gain `kind` and `jobId`, and delegation entries stay as they are. Default: yes.
10. Stop on a background thread whose run has already ended (job in review or failed): the stop route discards the job and cancels the gate instead of answering that the run is over. Default: yes (R16).
11. W3 apply holds the main Space's run reservation while it writes, so a new task cannot start on the old HEAD. Default: yes (W3 plan confirms).

### BG2 Ask for changes (one VAM wave, built 2026-12-10)

Spec `spec/features/background-agents/2-ask-for-changes.md`. Scenarios `asking-a-background-job-for-changes-continues-on-the-latest-files` and `asking-for-changes-clears-a-conflict-and-tells-the-agent` (active); the 9 BG1 background scenarios stay green.

- [x] `BG-2.0` Runner: test-only `submit: { gate, response, refused, as }` (SUBMITTED on the newest pending gate with that step id); `background.record` joins the known events. Files: `crates/vam-e2e/src/{scenario,engine,check,events,notifications}.rs`, `e2e/README.md`.
- [x] `BG-2.1` Taking the decision. R39, R40, R41, R67. `Decision.response_json`; SUBMITTED with exactly `{choice: "changes", message}` (1 byte to 8 KiB, not blank, not trimmed) is Ask for changes, anything else and AMENDED stay 400; failed job 409, job not in `review` 409, revoked agent 403 with `applyRefused`; the gate settles as SUBMITTED (`GateEnd::Submitted`) in the same store step. Files: `background/review.rs`, `background/changes.rs`, `background/apply.rs`, `api/decide.rs`.
- [x] `BG-2.2` The fresh copy. R42, R43, R44, R45. `vam_storage::rebuild_copy` (main's latest files, the copy's changes on top, copy wins on overlaps and file-versus-folder clashes, the copy's own `.vam/` and `workspace/.vam/`); manifest committed under the copy, job `running` with the new `base_manifest` and `changed_files = {rebuilding}` in one store step, copy HEAD moved by compare-and-set in the start step (`prepare_start`). Files: `vam-storage/src/three_way.rs`, `background/changes.rs`, `background.rs`.
- [x] `BG-2.3` The run that carries on. R46, R47, R48. New PENDING run on the same thread keyed by the gate, message plus host note, started by the existing queue pass; `replay_on` finds the job by the run's `background:<job_id>` source, so the original `background_start` replay returns the same job. Files: `background/changes.rs`, `background.rs`.
- [x] `BG-2.4` Record and board. R49, R50. `vam.v1.background.record` with `state: running` and `overlaps`; `task_board::on_background_state` running gives `in_progress` "changes asked". Files: `background/changes.rs`, `task_board.rs`.
- [x] `BG-2.5` Docs. R51. openapi (`DecideApprovalRequest.response`, decide description, `RunStatus.spaceId` and `threadId`), SDK types regenerated, `runtime/workflow.md`, `runtime/tools.md`, `telemetry/event-catalog.md`.

## Progress log

| Date | What | Scenarios | Fix cycles |
|---|---|---|---|
| 2026-12-10 | Design (087e6f68) and BG1 spec (7f475140) approved, Apply pending Q1; BG1 wave plan drafted (W0-W2 ready, W3 waits on Q1) | 0/8 | — |
| 2026-12-10 | W1 built (BG-1.1 to BG-1.7): `background_start`, checks before the card, record with hidden copy Space, queue start, origin, link, receipt, `started` event | 3/8 active (the W1 three pass), 4 delegation scenarios green | — |
| 2026-12-10 | W2 built (BG-1.8 to BG-1.13): three-way compare, review gate and card, Discard, Stop, 7-day expiry, revoked agent, erase of copies, events, board moves, host record, docs; the W1 follow-ups (hidden Space route guard, main run's model, failed gate for a run that cannot start, orphan copy sweep, review gate kept out of the playbook decide and timeout paths) | 5/8 active (the W1 three and both W2 pass; the three Apply scenarios wait for W3); the W2 CI line's 8 and the W1 six, 14 in all, green | 2 (discard scenario mock rule for the resume message; `wait-run` followed a run from the wrong event cursor) |
| 2026-12-10 | W3 built (BG-1.14): Apply as a host step (`background/apply.rs`): APPROVED sets `applying` and is answered at once, the queue pass applies when the main Space is free holding its reservation, new manifest then snapshot then HEAD by compare-and-set (`vam-storage` `compare_and_set_head`, `apply_changes`), conflicts reopen the gate with the first expiry, a crash is finished at start, revoked agent refuses APPROVED on the card. Fixed in W2's compare: the guest's `workspace/.vam/` (observation log, written by every run) is ignored like the top-level `.vam/`, or every real job reported a conflict | 7/8 active (the first two Apply scenarios and the W2 five pass; `a-background-job-that-conflicts-is-not-applied` stays pending: its `then.2` reads `of: 0` but the event is on run 1; it passes with `of: 1`) | 3 (guest `.vam` conflict, the bg mock rule matched the resume message as in W2, `of: 3` in the waits scenario named a run that does not exist) |
| 2026-12-10 | BG1 verified: all 38 requirements met, 8 scenarios active (W3 #433 merged); BG2/BG3 specs approved (defa592) | 8/8 | — |
| 2026-12-10 | BG2 built (BG-2.0 to BG-2.5): Ask for changes, rebuilt copy, new run on the same thread, record and board tick, docs; R39 to R51 and R67 met | 11/11 background scenarios (the 9 BG1 and the 2 new) | 0 |
| 2026-12-10 | BG2 verified: #435 merged (46941b8), CI green, spec review no blockers; route's 16 KiB response cap now checked first | 11/11 | 0 |
| 2026-12-10 | BG3 verified: Squrell-App #103 merged into its lane (bb0be07), PR tests green, spec review no blockers; bg3 fixtures matched JSON printed by a VAM unit test | 7/7 app e2e | 0 |
