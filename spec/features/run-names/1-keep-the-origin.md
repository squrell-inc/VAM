---
feature: Run names
code: RN
lane: run-names (branch fix/run-names)
phase: RN1
title: Keep the origin of saved-again turns
status: approved
approved_by: Roshan, 2026-12-24, with all five recommended answers; RN-R21 added by Roshan, 2026-12-24
design: design/run-names.md (sections 2 to 7, phase line 1 in section 9)
depends_on: none
tracker: .cursor/workstreams/run-names.md (made at /build)
new_routes: none
changed_routes:
  - GET /v1/workspaces/{id}/threads/{thread}/messages gains `origin` on saved-again records (approved by Roshan 2026-12-24)
locked_decisions_relied_on:
  - Design section 8 (Roshan 2026-12-24): one optional field in the saved log format, which stays version 1
  - Agent-runtime decision 23: the thread's conversation lives in its append-only, hash-chained log, and only the host writes it
  - Agent-runtime decision 12: files and conversation roll back together; nothing outside the VM is rolled back or repeated
  - Agent-runtime decision 3: a message sent while the agent works is a steer
  - Log rule (agent-runtime archive, Phase 2): readers of version 1 ignore fields they do not know
---

# RN1: Keep the origin of saved-again turns

Notes: read against VAM `fix/run-names` at `22ecefe` (code same as main `51058d0`).

## Intent

When VAM hides old turns and saves them again, each copy says which run, time and place it first came
from. The messages route shows it, and VAM's own counts stop crediting old turns to the newest run.

## Out of scope

- The app (RN2). Stopping a run when the past cannot be loaded (RN3, ids from RN-R51).
- Rewriting old logs. Changing when results are shortened, or what the agent sees.

## Answered by the owner

Roshan approved all five recommended answers on 2026-12-24.

1. **Is the same tool call id always enough to call two turns the same?** Some models use the same id,
   such as `call_0`, again in a later turn. A new step could then be labelled as an old one and not be
   counted. Answer: for a tool result, yes, in the same place in the list. For a turn where the
   agent calls tools, every call must also have the same tool name and arguments. Affects RN-R2.
2. **After a chat was summarised, VAM can save the summary and the kept turns again. Do they get an
   origin?** The design does not cover this path. Answer: the turns do, by the same rule. The
   summary does not, because it is not a turn. If the summary itself changed, nothing after it can be
   matched, so nothing gets an origin. Affects RN-R6.
3. **On that same path the old turns are not marked as hidden, so a receipt can see a turn and its
   copy. Count both?** With only the design's rule, one memory lookup would count twice. Recommended:
   no, count each call once. Affects RN-R11.
4. **The design missed three more readers. Fix them here?** Stop and crash recovery both look for what the run did since its
   last finished step, and take copies of old turns for new work. A stop can then hide the run's latest
   turns although no file was undone. A run picked up after a crash can lose its own prompt.
   The list of web links a new run may take over also goes by the wrong run names. Answer: fix all
   three. A copy counts at the place where its turn was first saved. Affects RN-R16 to RN-R18.
5. **When a stop or crash hides a finished outside action, VAM writes that action into the chat again.
   Does it get an origin?** Today it also counts as an extra step after a crash. Answer: yes for
   the call. Its result gets one only if the log already held a result for that call. Affects RN-R7.

## Requirements

A "turn" is one saved message in the main conversation. A "copy" is a turn that VAM saved again. Its
"first copy" is the record where that turn was saved for the first time. "Identical" means the same
message digest (`wire_sha256`). RN-R11 to RN-R18 and RN-R21 can only recognise a copy by its `origin`: a record
without one is read as today (RN-R19).

### Writing the origin

**RN-R1** WHEN VAM saves a turn again that is the same as the old turn in its place THE SYSTEM SHALL
save on the copy the run, time and place of the first copy, and leave `run` as the run that wrote the
copy.
Proves: saved-again-turns-name-the-run-they-came-from; unit test `a_shortened_result_and_the_turns_after_it_keep_their_origin`
Contract: log record field `origin: {run, ts, seq}`
Status: pending

**RN-R2** WHEN VAM decides whether two turns are the same THE SYSTEM SHALL compare the new list with the
turns the agent could still see, one place at a time, and accept an identical turn, a tool result with
the same call id, or an agent turn with at least one call whose calls are the same in number, order, id,
tool and arguments. (Answer 1)
Proves: unit tests `a_shortened_result_matches_by_call_id`, `a_reused_call_id_with_other_arguments_is_a_new_turn`, `two_different_answers_never_match`, `turns_hidden_by_a_stop_are_never_matched`
Status: pending

**RN-R3** WHEN a turn does not match, or its first run or time cannot be read, THE SYSTEM SHALL save it
without `origin`, treat every turn after the first one that does not match by RN-R2 as new, and drop, delay or refuse nothing.
Proves: saved-again-turns-name-the-run-they-came-from (the new prompt has no origin); unit tests `matching_stops_at_the_first_turn_that_does_not_match`, `an_unreadable_origin_never_stops_the_save`
Status: pending

**RN-R4** WHEN VAM saves a copy again THE SYSTEM SHALL keep the origin that the copy already has, and use
that record itself as the origin if it has none.
Proves: saved-again-turns-keep-their-first-run-after-a-restart; unit tests `a_copy_of_a_copy_keeps_the_first_origin`, `an_old_copy_without_origin_becomes_the_origin`
Status: pending

**RN-R5** WHEN VAM restarts, a new run starts, or a stop hid the copies THE SYSTEM SHALL read origins back
from the log, so the next copies get the same origins as without the break.
Proves: saved-again-turns-keep-their-first-run-after-a-restart; unit tests `a_restarted_recorder_writes_the_same_origins`, `after_a_stop_hides_copies_the_first_run_is_kept`
Status: pending

**RN-R6** WHEN the list changes inside an already summarised part and VAM saves the summary and the kept turns
again (the `rebase` path, not the making of a summary) THE SYSTEM SHALL give the turns an origin by
RN-R2 and RN-R3 if the summary is unchanged, and never give the summary one. (Answer 2)
Proves: unit tests `turns_saved_again_after_a_summary_keep_their_origin`, `a_changed_summary_gives_no_origins`
Status: pending

**RN-R7** WHEN a stop or a crash hides a finished outside action and VAM writes it into the conversation
again THE SYSTEM SHALL give the call the origin of its hidden turn, and give its result one only if the
log already held a result for that call. (Answer 5)
Proves: unit tests `an_action_written_again_keeps_its_origin`, `an_answer_the_log_never_held_has_no_origin`
Status: pending

### The saved log and the route

**RN-R8** WHEN `origin` is saved THE SYSTEM SHALL put it in the record's header, so that changing it
breaks the tamper check, while the log stays version 1 and a version that does not know the field still
reads and verifies it.
Proves: unit tests `changing_an_origin_breaks_the_chain`, `a_record_without_origin_is_written_as_before`, `a_record_with_an_unknown_header_field_still_verifies`
Contract: log format version 1, one optional header field, left out when there is none
Status: pending

**RN-R9** WHEN a guest or an app sends anything THE SYSTEM SHALL never take an `origin` from it, and never
add `origin` to what the agent receives.
Proves: unit tests `an_origin_in_a_message_is_only_text`, `the_agents_context_is_the_same_with_and_without_origins`
Status: pending

**RN-R10** WHEN a thread's messages are read with `view=all` THE SYSTEM SHALL return `origin` on each record
that has one, and leave the field out of every other record and out of `view=context`.
Proves: saved-again-turns-name-the-run-they-came-from; unit test `the_context_view_has_no_origin`
Contract: `GET /v1/workspaces/{id}/threads/{thread}/messages`: `records[].origin: {run: string, ts: date-time, seq: integer}`, optional; no new error
Status: pending

### Reading the log by run

**RN-R11** WHEN a run's receipt counts memory lookups, saves and forgets THE SYSTEM SHALL count each visible
call once, for the run it first came from, where a call and its copy are one call because they have the
same first place, and two calls that only share an id stay two. (Answer 3)
Proves: a-long-runs-receipt-leaves-out-an-earlier-runs-memory-lookups; unit tests `a_copied_lookup_counts_for_its_first_run`, `a_turn_and_its_copy_count_once`, `two_lookups_with_one_id_count_twice`
Contract: `GET /v1/runs/{id}/receipt`, existing field `receipt.memory`
Status: pending

**RN-R12** WHEN VAM checks which steers a run already received THE SYSTEM SHALL skip copies, so that an old
message with the same words never marks a new one as delivered.
Proves: unit tests `an_old_message_with_the_same_words_is_not_a_delivery`, `a_steer_delivered_before_it_was_copied_still_counts`
Status: pending

**RN-R13** WHEN a run is picked up after a crash THE SYSTEM SHALL count its used steps without copies.
Proves: unit tests `copies_are_not_steps`, `an_action_written_again_is_not_a_step`
Status: pending

**RN-R14** WHEN VAM counts a run's loop warnings for the gap notes THE SYSTEM SHALL skip copies.
Proves: unit test `a_copied_loop_warning_counts_once`
Status: pending

**RN-R15** WHEN a copied message is read in either view THE SYSTEM SHALL show the sender and tagged people
of its first copy, also when the first copy is on another page, and never let a copy stand for the first
message of the run that wrote it.
Proves: a-report-saved-again-still-names-its-agent; unit tests `a_copied_message_keeps_its_tags`, `the_first_copy_may_be_on_another_page`, `a_copy_does_not_take_its_runs_sender`
Contract: existing fields `author` and `mentions` on the messages route
Status: pending

**RN-R16** WHEN a run is stopped or cut off THE SYSTEM SHALL place each copy at its first copy when it
lists the turns since the last finished step, for everything it does with that list, so that old file
writes hide nothing, old outside actions are not written again, and a write from the unfinished step is
still rolled back. (Answer 4)
Proves: unit tests `copied_old_writes_do_not_roll_back_a_stop`, `a_copied_write_from_the_unfinished_step_still_rolls_back`, `an_old_copied_action_is_not_written_again`
Status: pending

**RN-R17** WHEN a run is picked up after a crash before its first finished step THE SYSTEM SHALL find the
run's own prompt without counting copies, and keep it in the conversation. (Answer 4)
Proves: unit test `a_picked_up_run_keeps_its_own_prompt_after_copies`
Status: pending

**RN-R18** WHEN a new run takes over the web links that earlier runs in the conversation had seen THE SYSTEM
SHALL name those runs by `origin`, so it takes the same links as if nothing had been saved again. (Answer 4)
Proves: unit test `copies_name_their_first_runs_in_the_context`
Status: pending

**RN-R21** WHEN VAM saves a tool result again and the copy has an `origin` THE SYSTEM SHALL not treat it as a new
result for skill cards, so a card an earlier run already showed does not show again. A copy without an
`origin` is handled as today.
Proves: unit test `a_result_saved_again_shows_no_second_card`
Status: pending

### Older threads and docs

**RN-R19** WHEN a thread has copies from before this change, or from an older VAM, THE SYSTEM SHALL read
those records as today and rewrite none of them.
Proves: unit test `copies_without_origin_read_as_before`
Status: pending

**RN-R20** WHEN RN1 is built THE SYSTEM SHALL describe `origin` in `docs/api/openapi.yaml`, the generated
SDK types and `docs/src/content/docs/storage/turn-commits.md`, and say that it is not the `origin` of the
thread detail, which tells who started the thread.
Proves: the SDK's `npm run check:gen`; the page is checked by reading
Status: pending

## Every reader of the log, and what it needs

| Reader | Needs |
|---|---|
| `memory_tool.rs:193` `memory_facts` | RN-R11 |
| `inbox.rs:473` `logged_user_messages_in` | RN-R12 |
| `resume.rs:250` `log_facts` | RN-R13; the check for gaps stays by `run` |
| `gap_notes.rs:272` `count_loop_warnings` | RN-R14 |
| `api/threads.rs:230` `mentions_by_seq`, `delegation/report.rs:1246` `agent_authors` | RN-R15 |
| `thread_recorder.rs:2448` turns since the last finished step (not in the design) | RN-R16 |
| `thread_recorder.rs:2427` the run's own prompt (not in the design) | RN-R17 |
| `thread_log/read.rs:360` the runs in the context, used by `api/mod.rs:3995` (not in the design) | RN-R18 |
| `memory_tool.rs:1188` `originals`, `pins.rs:747` `tool_arguments` | Nothing: they go by call id, newest first, and must still see copies |
| `task_board.rs:655` `fold_log_steps`, `api/threads.rs:378` `plan_from_records` | Nothing: they merge by step id |
| `thread_recorder.rs:949` `attach_guest_tool_cards` (found at /build) | RN-R21 |
| `thread_context.rs:264` `latest_suspend`, `thread_recorder.rs:829` `first_task_start_seq` | Nothing: they read records that are never copied |

On `feat/read-threads`, `read_threads/view.rs` `named_copy` looks for `origin` in the record's body. When the two
lanes meet, it must read the header field instead. Until then it finds copies by matching, so nothing breaks.

A reader of the whole log loses nothing by skipping copies when the first copy is hidden, because it reads
hidden turns too.

## Scenarios (new)

- `saved-again-turns-name-the-run-they-came-from`: run 1 reads a large file and answers; run 2 reads until the
  old result is shortened. Run 1's answer has a copy with `run` 2 and `origin.run` 1, and run 2's first
  saved prompt has no `origin`.
- `saved-again-turns-keep-their-first-run-after-a-restart`: the node restarts, then run 3 shortens again. The
  newest copy of run 1's answer still names run 1 and has `origin.ts` and `origin.seq` (unit tests check the
  exact place).
- `a-long-runs-receipt-leaves-out-an-earlier-runs-memory-lookups`: run 1 looks something up; run 2 only reads
  files until run 1's turns are saved again. Run 2's receipt has no memory part.
  The large result comes before the lookup, and the scenario checks that the lookup's copy has an `origin`.
- `a-report-saved-again-still-names-its-agent`: a second agent's report comes back, then a long run saves it
  again. Every record of the report names that agent, and none says "You". The scenario checks that a
  copy with an `origin` exists.

Existing scenarios that must stay green (they prove nothing new): `a-cleared-tool-result-is-opened-with-memory`,
`steer-changes-the-running-task`, `effect-is-not-repeated-after-the-guest-crashes`, `a-loop-stop-becomes-gap-notes`,
`workspace-matches-conversation-after-vm-stop`, `thread-history-lists-tool-results`, `a-cleared-result-is-found-by-query-after-compaction`,
`a-result-summarized-by-compaction-is-reopened-from-the-log`, `follow-up-after-compaction`,
`compaction-keeps-an-early-correction`, `too-many-images-wait-for-clearing`, `follow-up-after-a-stop-sees-the-external-effect`,
`receipt-counts-effects-after-a-crash`, `work-survives-vamd-restart-mid-task`,
`a-tag-sent-to-a-busy-assistant-counts-in-that-task`, `the-assistant-hands-work-to-another-agent-and-reports-back`.

Test tooling: no new runner step. `thread-records` can already check `origin`, and the harness setting
`context.clearing.everyRounds` makes shortening come sooner. A crash or a stop at the exact moment after a
copy cannot be timed in a scenario, so those cases are unit tests.

## Release notes

- After a long run, each saved-again turn says which run and time it first came from.
- Receipts, step counts, delivered messages, loop warnings, senders and tags stay right after a long run.
- Threads that were already mislabelled keep their old labels. Needs a node update.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | RN-R21 (new) | B | Roshan, 2026-12-24 (decision card "Approve, add the card fix") | the RN1 PR | Old skill cards could show again in a later run |
