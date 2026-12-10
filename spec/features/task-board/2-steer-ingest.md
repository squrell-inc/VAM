---
feature: Task board
code: TB
lane: task-board (branch feat/task-board)
phase: TB2
status: approved
approved_by: coordinator for Roshan (owner), 2026-12-10, under Roshan's harness delegation; Roshan confirmed in thread 2026-12-10 03:53Z
design: design/task-board.md (§2 sequence "ingest", §9 Steer ingest, §10 last bullet, §11 row "Memory broker down", §12 row MEI, §5 TB2)
depends_on: [M8 (shipped)]
tracker: .cursor/workstreams/task-board.md
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - N4 (Roshan 2026-12-09): ingest the person's steers as episodes; yes for personal runs, never in shared Apps, never review-card bodies. Changes MEI's "the run's prompt and nothing else"
  - Agent-runtime 24: memory holds only what a person said; never tool, web or model text
  - Agent-runtime 23: the thread's conversation stays in its log; the broker keeps the person's words only as erasable episodes
  - Inbox rule (AR-3.5, V.3): a steer's text is kept only until the guest applies it; steer-at-turn-boundary unchanged
  - MEI-R3 to MEI-R6 and MEI-R12 (spec/features/memory/8-episodic-ingest.md): gates, call path, outcome event, idempotency
---

# TB2: Steer ingest

Notes: read against VAM main `0ae71a9`. A steer lives in `run_inbox` until an acknowledgement
names it; `inbox::ack_through` (`inbox.rs:74`) calls `mark_steers_delivered`, which clears the
text. Prompt ingest is `memory_ingest::after_terminal` (`memory_ingest.rs:55`). `run_inbox` rows
carry `owner_user_id`, `seq`, `mode` and mention ids.

## Intent

A message the person sends to their own running task (a steer) becomes a memory episode, like the
prompt that started the task. vamd sends it to the broker's host-only `ingest` when the guest has
applied it, under the same gates as the prompt, before the text is cleared. Nothing is kept longer
than today, and the run is never changed or slowed by it.

## Out of scope

- Side questions (`ASK`, second cut) and review-card comments; question-card answers and approval
  notes (MEI later list).
- QUEUE messages: they start their own runs, whose prompt is already ingested.
- Any change to the broker, the `ingest` arguments, recall, the receipt, routes or protos.

## Allowed routes

None.

## Requirements

**TB-R17.** WHEN `ack_through` marks steers of a run delivered THE SYSTEM SHALL, for each such row with `mode` steer, read its text, `seq`, `owner_user_id` and received time before the text is cleared, and hand them to steer ingest. The clearing and the `inbox.delivered` event stay as today.
Scenario: `the-assistant-recalls-what-the-person-said-mid-task` (new); unit test `delivered_steer_text_is_read_before_clear` (new)
Status: approved

**TB-R18.** WHEN steer ingest runs THE SYSTEM SHALL call `ingest` only when every MEI-R3 gate holds for the run (broker approved and enabled; `runs.source` empty; not a shared-App run; stamped `app_id` empty; stamp clean) and the steer's `owner_user_id` equals the stamped person, and the trimmed text is not empty. Otherwise it calls nothing.
Scenario: `a-steer-in-a-shared-app-keeps-no-episode` (new); unit tests `steer_ingest_gates_match_prompt_ingest` (covers source, App and stamp gates), `another_users_steer_is_not_ingested` (new)
Status: approved

**TB-R19.** WHEN steer ingest calls `ingest` THE SYSTEM SHALL use the MEI-R4 call path with arguments `{text, said_at}` only: `text` = the steer as the person typed it (the stored row text, not the mention-expanded delivered text), `said_at` = the row's received time as RFC 3339 UTC, the run's id and thread id, and `idempotency_key` `ingest:<run_id>:steer:<seq>`.
Unit tests: `steer_ingest_args_and_key` (new), `mentions_are_not_expanded_in_the_episode` (new)
Status: approved

**TB-R20.** WHEN steer ingest runs THE SYSTEM SHALL run it off the `PullInbox` reply path (a spawned task with the MEI 5 s limit), so the reply to the guest is not delayed, and a broker failure, refusal or timeout SHALL leave the run, the inbox rows and the delivery unchanged and log no message text.
Unit tests: `steer_ingest_does_not_block_pull_inbox`, `a_broker_failure_changes_nothing_in_the_inbox` (new)
Status: approved

**TB-R21.** WHEN steer ingest has called `ingest` THE SYSTEM SHALL append `vam.v1.memory.ingested` `{broker_id, outcome, source: "steer"}` to the run (MEI-R6 plus `source`; the prompt event gains `source: "prompt"`), with no text and no fact id.
Scenario: `the-assistant-recalls-what-the-person-said-mid-task` (new; expects the event with `source: steer`); unit test `ingested_event_names_its_source` (new)
Status: approved

**TB-R22.** WHEN the same steer is acknowledged again (a retried acknowledgement, a suspend tail, a vamd restart) THE SYSTEM SHALL send the same key, so the broker keeps one episode (MEI-R12); a steer whose text was already cleared is not sent.
Unit test: `a_repeated_ack_sends_one_key` (new)
Status: approved

**TB-R23.** WHEN TB2 ships THE SYSTEM SHALL update the episodic memory docs and `design/memory-broker.md` (ingest section) to say steers are ingested on delivery, with the same gates, and update MEI's intent line by a Spec-Change note in `spec/features/memory/8-episodic-ingest.md`.
Check: docs CI
Status: approved

## Scenarios (new)

- `the-assistant-recalls-what-the-person-said-mid-task`: person starts a slow task, steers "my budget code is K-17", task ends; a new thread's `memory {kind: personal}` recall returns the steer as an episode; `memory.ingested` with `source: steer` on the first run.
- `a-steer-in-a-shared-app-keeps-no-episode`: same in a shared App; no `ingest` call, no event.

Existing scenarios that must stay green: `steer-changes-the-running-task`, `the-assistant-recalls-what-the-person-said-in-an-earlier-thread`, `a-shared-app-run-keeps-no-episode`, `a-message-with-a-secret-is-not-kept`, `ingest-is-never-offered-to-the-model`.

## Spec changes

- Class B, approved (N4): MEI's "the run's prompt and nothing else" becomes "the run's prompt and the person's delivered steers". Recorded in TB-R23.
- Class A: `memory.ingested` gains `source` (additive).
