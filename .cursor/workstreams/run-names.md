# Workstream: Original run names, and never lose a thread's past

```yaml
status: shipped
slug: run-names
current_phase: RN1, RN2 (Squrell App) and RN3 verified on local runs; the lane is complete and not released
branch: fix/run-names
design_docs:
  - design/run-names.md                                         # approved 2026-12-24
specs:
  - spec/features/run-names/1-keep-the-origin.md                # RN1, approved 2026-12-24 (RN-R1 to RN-R21)
  - spec/features/run-names/3-stop-when-the-past-cannot-load.md # RN3, approved 2026-12-24 (RN-R51 to RN-R60)
```

## Goal

A saved-again turn keeps the name of the run it came from (RN1, RN2), and no run ever goes on silently without its
thread's past (RN3). Done means the phases are released to `main` with their scenarios active and green.

## Locked decisions

1. The thread log is append-only. Nothing is rewritten or deleted.
2. When a thread's past can't be loaded, the run stops before it starts and asks to retry (design section 10).
3. The texts in RN-R52 and RN-R55 are exact.
4. No route, table, proto field or event type is added by RN3.
5. Build waves run no CI. The session's own test runs are the gate; CI runs at the release to `main` (owner, 2026-12-24).
6. All open VAM lanes ship in one release (owner, 2026-12-24).

## Phases

| Phase | Outcome | Size | Depends on | Plan |
|---|---|---|---|---|
| RN1 | Saved-again turns keep their first run, and VAM's own counts use it | S | none | merged into the lane, verified on local runs |
| RN2 | Squrell App uses it | S | RN1 | merged into the Squrell-App lane `fix/run-names`, verified on local runs |
| RN3 | A run stops when its past can't load; a gate decision keeps the past | S | none | merged into the lane, verified on local runs |

### Phase RN1: Keep the origin of saved-again turns

**Spec:** `spec/features/run-names/1-keep-the-origin.md`.
**Exit:** four scenarios `active` and green, the named unit tests and `npm run check:gen` green, RN-R1 to RN-R21
`Status: met`. Decide: NOW. Proof 2 (the wrong run name is a confirmed defect), cost 2 (one new field on one route).
The rubric says SLICE for that; it is planned whole because the owner approved the whole spec.

#### Code map (lane at `9014280`, code same as `51058d0`)

`crates/vam-storage/src/`

- `thread_log.rs`: `Record:438`, `NewRecord:478` (`new:490`), `AppendReceipt:511`, `parse_line:567`, `build_line:602`.
  `parse_line` already digests every header field it does not know, so the tamper check needs no change (RN-R8).
- `thread_log/tree.rs`: `append_locked:300` has one `ts_ms` for a whole batch (322) but returns only `first_seq` and
  `head` (404). The gap that replaces a too large record (342) copies the rest of it, so it must clear `origin`.
  `fork:495` copies raw lines, so a fork keeps origins as they are.
- `thread_log/read.rs`: `assemble_context:344`, the run of each message (360). `records_without_rollbacks:314` is unchanged.

`crates/vam-orchestrator/src/`

- `thread_recorder.rs`
  - `State.context:99`: today `(seq, digest)` only. Filled or changed at `load:628` (663), `record_request:1001`
    (1372 to 1382), `record_summary_response:1701` (1787), `record_response:1972` (2112), `record_suspend:2144` (2290).
  - `record_request`: prefix match at 1211, rebase test at 1262, rollback after it, the re-append loop at 1306.
  - `record_interrupted_inner:2364`: own prompt 2427, `after` list 2448, actions written again 2519 to 2560.
- `memory_tool.rs` `memory_facts:193`; `inbox.rs` `logged_user_messages_in:456` (filter 473); `resume.rs` `log_facts:242`
  (250); `gap_notes.rs` `count_loop_warnings:265` (272).
- `api/threads.rs`: `main_user_messages:201`, `mentions_by_seq:230`, `record_json:288`, `list_messages` (843 to 857).
  `context_record_json:335` does not change. `delegation/report.rs` `agent_authors:1236` does not change either: its
  caller gives it only first copies.
- `thread_context.rs:178` and `api/mod.rs:3995`: **no change**. They pass on the runs that `assemble_context` names.

Docs: `docs/api/openapi.yaml:5414` (record properties from 5511), `sdk/typescript/src/generated/openapi.d.ts` (generated),
`docs/src/content/docs/storage/turn-commits.md` section 6.

**Guest:** no change, the image is not rebuilt. Crates changed: `vam-storage` and `vam-orchestrator`, both inside `vamd`.
Adding fields breaks three `Record {}` test literals: `pins/tests.rs:308`, `api/threads.rs:1090`, `task_board/tests.rs:279`.

#### How the origin is built

1. **Storage.** `Origin {run, ts, seq}` as an optional header field on `Record` and `NewRecord`, written only when set.
   `AppendReceipt` also returns the batch's `ts`, so the recorder knows the time of what it just wrote without a read.
   Two helpers on `Record`, first run and first place: `origin` when there is one, else the record itself. All readers use them.
2. **In memory.** Each `State.context` entry holds its seq, digest, first place (run, ts, seq, or "unreadable") and what
   RN-R2 compares: the tool result's call id, or a digest of the agent turn's calls in order (id, tool, arguments).
   The summary entry is marked, so it never gives or gets an origin. No message text is kept.
3. **After a restart, or in a new run.** `load` already reads the whole log. It joins the seqs of `assemble_context` to
   the record headers: `origin` if present, else run, ts and seq of that record. One path covers a restart, a new
   run, a failed write (`note_failure` clears `loaded`) and a stop. After a stop the first copies are visible
   again, because its rollback also hides the earlier `prefix_mismatch` rollback (`read.rs:314`).
4. **Matching.** One pure function walks the old entries and the new list from the first new save (`start`), one place at
   a time, and stops at the first pair that does not match by RN-R2. Everything after it has no origin.
   - Prefix mismatch: `start = k`, old entry `i` against new turn `i`.
   - Rebase: `start = 1` after the summary. If `k == 0` the summary changed and nothing gets an origin. If not, places 1 to
     `k - 1` are identical turns that are saved again, and the walk goes on from `k`.
   - A request that only adds turns, and a resample, save nothing again and never call it.
5. **An unreadable origin** (run or time empty, or a wrong shape) gives a copy without `origin`. The walk goes on, because
   RN-R3 stops only at a turn that does not match.

#### What makes it harder than the spec says

- **RN-R7 writes one hidden turn as several records,** one call each (2519), all with the same `origin.seq`. So RN-R11 must
  count by first place **and call id**. By first place only, the second action of a turn is lost.
- **RN-R13 changes which way a crashed run goes.** Today copied agent turns make `model_requests` more than 0. Without them,
  a run cut off before its first answer reaches `NothingDecided` and starts over. That is right, and it is what a
  thread without copies does today. It is also the branch RN3 changes. See open question 2.
- **RN-R16:** the rollback record's `dropped` number counts the filtered list, so it gets smaller after copies. No VAM code reads it.
- **RN-R17:** the prompt must be the first user record of the run **without** an origin, not the first by first place.
- **RN-R6 on receipts:** after a rebase both the turn and its copy are visible, so today's result is a double count.
- **Scenario 2 needs a special set-up.** A second shortening saves again only what comes after the first result it
  shortens. If run 1's results are all shortened in run 2, run 3 never touches run 1's answer. See the table below.

#### Scenario delta

All are new, `needs: process`, mock model. Checked against the code: the runner has every step (`any`, `max`, `absent`,
`{{run:N}}`, `of:`, `restart-vamd`, `harness` on `chat`). **No runner step is missing**, and none waits for RN-3.1.

| Scenario | Requirements | Given | Set-up | Fails today at |
|---|---|---|---|---|
| `saved-again-turns-name-the-run-they-came-from` | R1, R3, R10 | `org-admin`, `agent-with-builtins` | run 1: 4 large reads, answer. Run 2: reads until shortened | `then.0`: a copy of run 1's answer with `run` 2 and `origin.run` 1. `then.1`: exactly one record of run 2's prompt has no `origin` |
| `saved-again-turns-keep-their-first-run-after-a-restart` | R4, R5 | the same | run 1: **8** large reads, answer. Run 2: 2 reads (shortens the first 4). Restart. Run 3: 4 reads (shortens the next 4) | `then.0`: a copy of run 1's answer with `run` 3, `origin.run` 1, `origin.ts` and `origin.seq` present |
| `a-long-runs-receipt-leaves-out-an-earlier-runs-memory-lookups` | R11 | `org-admin`, `agent-with-builtins-and-memory` | run 1: 4 large reads, then one lookup; its receipt counts 1. Run 2: 5 or more reads | `then.0`: run 2's `receipt.memory` is absent. `then.1`: the lookup's copy has an `origin` |
| `a-report-saved-again-still-names-its-agent` | R15 | `org-member`, `agent-that-delegates`, `agent-plain` | the boss runs `seq 1 3000` three times, then delegates; the report comes back; a long run in the same thread makes 6 small calls | `then.0`: every record with `<vam:report` has `author.kind: your_agent` and names the agent. `then.1`: one of them has an `origin` |

`expectFail: { step: then.0, class: product }` on all four. For wave 0:

- The guest shortens only when there are more than 6 tool results and the older ones hold 8,000 tokens (bytes / 4, each at
  least 1 KiB) (`context_window.rs:20-24`). The 9 KB note of `a-cleared-tool-result-is-opened-with-memory` gives this in
  4 reads. Keep one result under 16 KiB. The `write_file` result counts as one of the results.
- `everyRounds` is counted from the start of each run. Set `context.clearing.everyRounds: 1` and `loop.detect: false` on
  each long `chat`. No scenario uses `everyRounds` yet, so check that it works first.
- Mock markers such as `[r03]` stay in the history. Use other markers in each run.

Guards: the 16 existing scenarios listed in the spec.

#### Items

| Item | Scope | Requirements | Tests |
|---|---|---|---|
| RN-1.1 | The four scenarios, `pending`, each red at the step above | R1, R3, R4, R5, R10, R11, R15 | the four scenarios |
| RN-1.2 | `vam-storage`: the header field, the receipt's `ts`, the two helpers, `None` on a gap | R8 | `changing_an_origin_breaks_the_chain`, `a_record_without_origin_is_written_as_before`, `a_record_with_an_unknown_header_field_still_verifies` |
| RN-1.3 | Recorder: the richer context entry, the match function, both save-again paths, `load` | R1 to R6, R9 | `a_shortened_result_and_the_turns_after_it_keep_their_origin`, `a_shortened_result_matches_by_call_id`, `a_reused_call_id_with_other_arguments_is_a_new_turn`, `two_different_answers_never_match`, `turns_hidden_by_a_stop_are_never_matched`, `matching_stops_at_the_first_turn_that_does_not_match`, `an_unreadable_origin_never_stops_the_save`, `a_copy_of_a_copy_keeps_the_first_origin`, `an_old_copy_without_origin_becomes_the_origin`, `a_restarted_recorder_writes_the_same_origins`, `after_a_stop_hides_copies_the_first_run_is_kept`, `turns_saved_again_after_a_summary_keep_their_origin`, `a_changed_summary_gives_no_origins`, `an_origin_in_a_message_is_only_text`, `the_agents_context_is_the_same_with_and_without_origins` |
| RN-1.4 | Route: `origin` in `record_json` only. OpenAPI, generated SDK types, `turn-commits.md` | R10, R20 | `the_context_view_has_no_origin`; `npm ci && npm run check:gen` (it compares with git, so run it after the commit) |
| RN-1.5 | Stop and crash: the `after` list placed at the first copy, the run's own prompt, origins on actions written again (the result takes its origin from the hidden result with that call id, if the log had one) | R7, R16, R17 | `an_action_written_again_keeps_its_origin`, `an_answer_the_log_never_held_has_no_origin`, `copied_old_writes_do_not_roll_back_a_stop`, `a_copied_write_from_the_unfinished_step_still_rolls_back`, `an_old_copied_action_is_not_written_again`, `a_picked_up_run_keeps_its_own_prompt_after_copies` |
| RN-1.5b | Skill cards: `attach_guest_tool_cards` skips results that got an origin | R21 | `a_result_saved_again_shows_no_second_card` |
| RN-1.6 | Whole-log readers skip copies: steers, used steps, loop warnings. The gap check in `log_facts` stays by `run` | R12, R13, R14 | `an_old_message_with_the_same_words_is_not_a_delivery`, `a_steer_delivered_before_it_was_copied_still_counts`, `copies_are_not_steps`, `an_action_written_again_is_not_a_step`, `a_copied_loop_warning_counts_once` |
| RN-1.7 | Readers of what is visible: the receipt counts by first run, first place and call id; the context's runs by first run | R11, R18, R19 | `a_copied_lookup_counts_for_its_first_run`, `a_turn_and_its_copy_count_once`, `two_lookups_with_one_id_count_twice`, `copies_name_their_first_runs_in_the_context`, `copies_without_origin_read_as_before` (all readers) |
| RN-1.8 | Senders and tags: authors are worked out on first copies, then given to each copy by `origin.seq`; tags are checked against the first run | R15 | `a_copied_message_keeps_its_tags`, `the_first_copy_may_be_on_another_page`, `a_copy_does_not_take_its_runs_sender` |
| RN-1.9 | Scenarios `active`, spec `Status: met` | all | `cargo run -p vam-e2e -- check` |

Coverage check: R1 to R6 and R9 in 1.3, R7 in 1.5, R8 in 1.2, R10 and R20 in 1.4, R11, R18 and R19 in 1.7, R12 to R14 in
1.6, R15 in 1.8, R16 and R17 in 1.5. All 20 requirements and all the spec's unit tests have an item.

#### Waves (one PR into the lane, one commit per wave)

| Wave | Items | Turns green | Model | Budget | Depends on | Status |
|---|---|---|---|---|---|---|
| W0 | RN-1.1 | none (red, right reason) | Sonnet low | 45 min | the owner's OK | [x] |
| W1 | RN-1.2 to RN-1.4 | the first two | Sonnet medium: two crates, the saved log format and a route | 100 min | W0 | [x] |
| W2 | RN-1.5 to RN-1.9 | the last two | Sonnet medium: changes stop and crash recovery | 90 min | W1 | [x] |

W1 and W2 ship together: `origin` alone is safe, but the readers need it. Then a read-only spec review, Sonnet medium. At
most two fix cycles. No CI (locked decision 5): the session runs `cargo fmt`, clippy for both feature sets, the
`vam-storage`, `vam-orchestrator` and `vam-e2e` unit tests, `check:gen`, the four scenarios and the 16 guards.

**Beside RN3.** RN1 changes none of RN3's functions, and no file that RN3 plans to change except this tracker. They meet in
two places. RN-R13 sends more crashed runs into the `NothingDecided` branch that RN3 changes, so RN-R58 then covers
them too. RN3's gate fix (RN-R60) takes away one cause of copies. `latest_suspend` reads records that are never copied.
Whoever merges second takes in the lane and also runs the other phase's tests and scenarios.

#### Open questions (each with its default)

1. **Answered by the owner 2026-12-24: add the card fix** (RN-R21, item RN-1.5b, W2). `attach_guest_tool_cards` treated every
   result saved again as first seen, and the "already has a card" check is per run (`outbox.rs:403`), so an earlier run's
   skill card could show a second time.
2. A run cut off before its first answer starts over with its prompt twice in the conversation: once from the log, once as
   the new task (`agent.rs:556`). Threads without copies do this today; RN-R13 and RN-R17 make threads with copies do the
   same. Default: **leave it**, as removing it needs a guest change. This is the same choice as RN3's question 1.
3. One PR for all three waves? Default: **yes**, as for RN3.

#### Known limits

- A run whose very first request stops matching early (for example, an old image's bytes are gone) saves old turns again
  without an origin. If it then crashes before its first finished step, an old message can be taken for its own prompt,
  as before RN1 (RN-R19 keeps such records as they are).
- `workspace-matches-conversation-after-vm-stop` needs a microVM and first runs on the release PR.

#### Team checklist (manual)

1. In one chat, ask an agent to read a large file several times and answer. Ask it again until it has read about ten times.
2. Open the second run's receipt. It shows no memory lookups that only the first run made.
3. Send a message while the agent works. It reaches the agent, also when an older message had the same words.
4. Stop a long run, then ask what it did last. It still knows its latest turns.
- Report: pass, or the step number with a screenshot.

### Phase RN2: Use the origin in the app

**Spec:** Squrell-App `spec/features/run-names/2-use-the-origin.md` (RN-R71 to RN-R82, `verified`). Built in Squrell-App #130.
The app and the node can be released in any order: without `origin` the app matches copies as before.

#### Team checklist (manual, app and node both with this lane)

1. Do steps 1 and 2 of RN1's checklist, then reload the chat. Each old message stands once, under its own run and time.
2. Let the last run wait for an approval. Its card is the last thing in the chat.
3. In a long chat that shows "Earlier messages were summarized", no question or answer shows twice.
- Report: pass, or the step number with a screenshot.

### Phase RN3: Stop when the thread's past can't be loaded

**Spec:** `spec/features/run-names/3-stop-when-the-past-cannot-load.md`.
**Exit:** three scenarios `active` and green, the named unit tests green, RN-R51 to RN-R60 `Status: met`.
Decide: NOW. Proof 2 (a confirmed defect), cost 1 (one PR, no new surface).

**The gate finding is confirmed** (2026-12-24, lane at `076582c`, process mode, mock model). A trial of
`a-gate-decision-keeps-the-earlier-conversation` went red at its first `then`. The thread log shows it: records 3 to 8
are the work before the gate, record 9 is the resumed `task_start`, record 10 is
`rollback {reason: prefix_mismatch, dropped: 6, to: 2}`. So every gate decision hides all earlier turns.

#### Code map (lane at `076582c`; `crates/vam-orchestrator/src/`)

- `api/mod.rs`
  - `run_lifecycle:3190`: the prepare failure already ends the run, with the raw error. `apply_thread_start:3214` can't fail yet.
  - `prepare_thread_context:3776`: turns every error into `OrchestratorError::Core(text)`, so `ContextError::TooLarge`
    is lost. It must return a typed error for RN-R55.
  - `stage_context:3854`: same, returns `String`. The test-only failure goes here.
  - `attach_log_resume_context:3891`: returns early without `hitl_denied` or `approved_tool` (the gate case), and logs
    and goes on for each failure.
  - `resume_run_after_hitl_decision:4875`: calls it at 5041, after the lease, the active segment and `RunTracking`, and
    before `record_task_start`. A failure must close what was opened: move the call above the lease, or undo both.
  - `fail_parked_resume:4793`: takes only a message; it needs the `reason` too. Its other callers stay byte-identical.
- `api/resume_run.rs:393`: the `NothingDecided` branch. The other failures in this file keep `resume_unavailable`.
- `thread_context.rs`: `latest_suspend:264` drops the log's `Integrity`. RN-R56 and RN-R57 need it.
- Guest: **no change**. A gate resume sets neither `hitl_denied` nor `approved_tool`, so `agent.rs:556` already puts the
  context's history before the task text and the decision. The guest image is not rebuilt for this phase.

#### Scenario delta

| Scenario | Change | Requirements | Given | `expectFail` |
|---|---|---|---|---|
| `a-run-stops-when-its-past-cannot-be-loaded` | new | RN-R51 to R54 | `org-admin`, `agent-plain` | the failing chat's `run: failed` step, product |
| `an-approved-action-does-not-run-when-the-past-cannot-be-loaded` | new | RN-R52, R54, R56 | `org-admin`, `agent-with-guarded-write` | the approval's `run: failed` step, product |
| `a-gate-decision-keeps-the-earlier-conversation` | new | RN-R60 | `org-admin`, `agent-plain`, `playbook-with-gate` | `then.0`, product |

Guards to run beside them: `gate-decided-finishes-the-run`, `decision-on-a-warm-session-resumes-once`,
`gate-offers-its-options-and-stop-ends-the-run`, `gate-left-open-shows-until-it-times-out`,
`receipt-names-who-decided-and-from-where`, and one follow-up chat and one denial scenario.

#### Items

| Item | Scope | Requirements | Tests |
|---|---|---|---|
| RN-3.1 [x] | Runner: step `thread-context: { fail: true \| false }` (a marker file in the node's state) and `absent: true` on `thread-records`. vamd: `stage_context` fails while the marker is there, only under the `process-guest` feature | none (test seam) | `vam-e2e` unit tests; a default build has no marker check |
| RN-3.2 [x] | The three scenarios, `pending`, each red at the step above | R51 to R54, R56, R60 | the three scenarios |
| RN-3.3 [x] | One typed load error (`too large` or `other`, with its cause) and one helper that writes the event once, logs the cause and gives the result JSON | R52, R53, R55 | `a_failed_load_is_one_event_and_keeps_the_cause_out_of_the_result`, `a_past_over_the_size_guard_asks_for_a_new_thread` |
| RN-3.4 [x] | New run and restart from the beginning end with it, before `task_start` | R51, R58, R59 | `a_failed_prepare_ends_the_run_with_the_load_result`, `a_restart_from_the_beginning_stops_when_the_past_cannot_load`, the two R59 tests unchanged |
| RN-3.5 [x] | Every resume ends with it; damaged log with no suspend and no older checkpoint ends; intact log goes on | R56, R57 | `a_failed_resume_load_ends_the_run_for_every_decision`, `a_resume_without_a_suspend_record_goes_on_as_today`, the legacy checkpoint test |
| RN-3.6 [x] | A gate resume with no older checkpoint gets the log's context | R60 | the gate scenario; a gate beside an undecided tool call (its open call is closed, nothing is hidden). The last lines of the legacy checkpoint test ("a gate decision is left alone", on a run that has a log) change on purpose |
| RN-3.7 [x] | `event-catalog.md` row; scenarios `active`; spec `Status: met` | all | `cargo run -p vam-e2e -- check` |

#### Waves (one PR into the lane, one commit per wave)

| Wave | Items | Turns green | Model | Budget | Depends on | Status |
|---|---|---|---|---|---|---|
| W0 | RN-3.1, RN-3.2 | none (red, right reason) | Sonnet low | 40 min | the owner's OK | [x] |
| W1 | RN-3.3 to RN-3.7 | all three | Sonnet medium: changes how runs end and resume | 90 min | W0 | [x] |

Then a read-only spec review, Sonnet medium. At most two fix cycles. No CI (locked decision 5): the session runs
`cargo fmt`, clippy for both feature sets, the `vam-orchestrator` and `vam-e2e` unit tests, and the scenarios above.
RN1 works on the same branch in other functions; whoever merges second takes in the lane and re-runs its tests.

**Plan approved** (Roshan, 2026-12-24, decision card). Both open questions take their defaults.

#### Open questions (each with its default)

1. After a gate decision the task text stands twice in the conversation: once where it was first sent, and once with the
   decision. Default: **leave it**, as today's resume message is built that way and removing it needs a guest change.
2. One PR for both waves? Default: **yes**.

#### Phase close

**Spec review** (read-only, Sonnet medium): RN-R51 to R60 met. Its finding that a failed resume kept the session's recorder
in memory is fixed.

**Not run anywhere yet:** CI, microVM mode, the smoke set, the `vam-runtime` tests. The release PR must be green in CI.

**Known limits, not fixed:**

- A run parked at a gate that still holds an old `run_checkpoints` row (parked by an old guest) resumes as before (RN-R60's wording).
- A gate resume on a damaged log that still shows an earlier `suspend` of that run goes on from the part before the damage,
  without a `log_warning` event.
- A gate that times out uses the same resume code; no test covers it with the past.

**Team checklist** (after the release)

- Setup: roll out vamd. No env var. RN3 itself needs no new guest image.
1. In a new chat, start a playbook that has a gate, and let it reach the gate. The gate card shows.
2. Decide the gate. The run goes on and finishes.
3. In the same chat ask "What did you do before the gate?". The agent describes the step it did before your decision.
- Report: pass, or the step number with a screenshot.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-24 | RN3 | Tracker opened, breakdown drafted, gate finding confirmed by a trial run |
| 2026-12-24 | RN3 | W0 (`3855369`) and W1: a run stops when its past cannot be loaded, and a gate decision keeps it; three scenarios `active`, RN-R51 to R60 `met` |
| 2026-12-24 | RN3 | Spec review 10/10 met, recorder clean-up, lane taken in. Scenarios: 14 green, 0 red; fix cycles: 0 |
| 2026-12-24 | RN1 | Breakdown drafted: four scenarios, nine items, three waves. No runner step and no guest change needed |
| 2026-12-24 | RN1 | W0 to W2: saved-again turns keep their origin, and receipts, steers, steps, senders, stops and skill cards use it. Four scenarios `active`, RN-R1 to R21 `met`, spec review 21/21. Scenarios: 22 green, 0 red, 1 waits for a microVM; fix cycles: 0 |
| 2026-12-24 | RN2 | Squrell-App #130: 16 planned unit tests, 2 from the review, 2 e2e; RN-R71 to R82 `met`, spec review 12/12. Checked on RN1's real `view=all` records; fix cycles: 1 |
