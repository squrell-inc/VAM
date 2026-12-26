---
feature: Tool use
code: TU
lane: tool-use (branch fix/tool-use)
phase: TU3
title: Honest answers
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: coordinator, under Roshan's message of 2026-12-24 19:31 UTC (approve recommendations overnight), with all recommended answers
approved_at: 2026-12-24
design: design/tool-use-part-3.md (all sections; the wordings in section 2 are the contract, as corrected by Q1, Q2, Q3 and Q9)
depends_on: the lane branch; merges after TU2 (both edit crates/vam-runtime/src/primitives.rs)
tracker: .cursor/workstreams/tool-use.md (made at /build)
requirement_ids: TU-R300 to TU-R349
new_routes: none
changed_routes: none
new_protocol: none (`ErrorStatus.code` keeps its field and values; vamd sets the right one)
locked_decisions_relied_on:
  - design/harness.md decision 5, errors are honest
  - Effect journal owner decision R1 and decision 11, a failed journal write blocks the call and a call with an unknown outcome is never sent again
  - Typed refusals with a suggested fix (S1), the fix line appears only on a real refusal
  - Tool use Part 3 section 5, every failure still stops the call; receipts, approvals and the decision record stay as they are
  - Tool use Part 3 section 9 (coordinator, 2026-12-25), one more try and then say VAM failed; "Nothing was sent" only where vamd knows the call never left
---

# TU3: Honest answers

Notes: read against VAM `fix/tool-use` at `7a84adc`. Traced by reading the code; nothing was run.

## Intent

An agent reads what really happened to its call and what to do next. VAM's own faults no longer read as
"denied by security policy", every cut says how to read on, 5 is sent as 5, and a JSON answer is an answer.

Words used below. A call is **new** when the model made it in this task, and **carried over** when it comes
from a restored round or an approval. A call is **proven unsent** when its journal row can be read, is
`intended`, and has `attempts` 0 (a row can go back to `intended` after a send, `effect_store.rs:413`).

Four fixed texts are used below:

- **NOT SENT:** `tool_error: VAM could not run 'x'. Nothing was sent. This is not a permission problem. Try once more, then say VAM failed.`
- **MAYBE SENT:** `tool_error: VAM failed while running 'x'. It may have gone through. Check before you try again.`
- **LOST:** `tool_error: VAM lost contact while running 'x'. It may have gone through. Check before you try again.`
- **NOT HERE:** `Error: Tool 'x' isn't available here.`

## Out of scope

- Any new field, route, table or stored value. How a journal row is settled.
- Whole numbers over 9,000,000,000,000,000 that already lost digits (tracked in the design).
- The model's rules and tool descriptions (TU1, TU2). The before-and-after test (TU4).
- Numbers sent to in-house brokers (they get protobuf numbers, not JSON).
- Bugs found on the way, listed under Q13.

## Questions

Answered: the coordinator took every recommended answer (*Rec*) on 2026-12-24. A requirement marked (Qn) holds that answer.

1. **A call that is picked up again.** The design says a security-check fault means nothing was sent. That is false when an earlier attempt of a carried-over call may have left. *Rec:* in the security check, NOT SENT for a new call and MAYBE SENT for a carried-over one.
2. **Code 8 in the security check.** The design reads any unknown code there as NOT SENT. Code 8 comes only when a stored answer is too big to replay (`brokers.rs:385`), so that call did run. *Rec:* MAYBE SENT.
3. **The run step.** The design says a token that doesn't match, or `UNAVAILABLE`, means nothing was sent. An expired token can be a used one, because expiry is checked before reuse, and today's "not sent" marker (code 14) is also given when the journal can't be read. *Rec:* vamd sends code 9 only for a call proven unsent. The agent's machine says NOT SENT for 9 alone, and MAYBE SENT for 13, 14 and anything unknown. A call with no journal row gets MAYBE SENT.
4. **Contact lost during the security check.** The design is silent. *Rec:* NOT SENT, because a tool can't run without a yes. Q1 still applies. An approved call whose task fails here stays as today.
5. **A service that doesn't answer** (timeout, broken reply, lost broker). Today it ends `; outcome unknown, check before retrying`, or has no hint. *Rec:* keep the service's error and end it with `It may have gone through. Check before you try again.`
6. **The note after an approval.** It says "the action did not happen" for any error (`agent.rs:3450`), which contradicts MAYBE SENT. *Rec:* for an outcome that is not known, say it may have gone through and must be checked.
7. **A file that can't be saved after a call worked** (`agent.rs:4014`). The result is dropped. *Rec:* MAYBE SENT.
8. **A gate that refuses bad arguments** (`todo_write`, `ask_user`, `choose_route`) uses code 7. *Rec:* keep today's words; only VAM faults change.
9. **A line over 256 KB.** The design says "use `grep` or `run`", but `grep` prints the whole line (`primitives.rs:844`). *Rec:* `[Truncated: line N is longer than 256 KB. Use run to read part of it, such as cut -c.]`
10. **Exactly 200 matches.** The note appears even if nothing was left out. *Rec:* show it only when there are more.
11. **Notes that a later cut removes.** The cap on several big results keeps the first bytes, so it drops the note at the end of a `read_file` or `run` result, or cuts its number in half. *Rec:* move a trailing note behind the cut and correct its lines and offset.
12. **What counts as tool inputs, and whose list.** *Rec:* an object, or a string that holds one, under `arguments`, `args` or `parameters`, or any `tool_input`. Names match exactly, not by provider alias (`echo_ping` for `echo.ping`). The list is the one the agent's machine sent, before vamd removes any (`broker.rs:1078`, `476`).
13. **Found, not fixed here.** *Rec:* track each one. (a) `text_call_N` ids repeat each round, so a second JSON-written call can be refused or answered with the first one's result (`text_tool_calls.rs:71`). (b) After stdout is cut, `run` may hang until its timeout if the program keeps printing (`exec.rs:817`). (c) A list inside a list becomes null in a skill's web call (`host_tools_http.rs:292`). (d) A Cedar evaluation error reads as a refusal (`vam-security/src/engine.rs`); telling it apart changes the decision type. (e) A `run_step` inner call answered from the journal reads "was not authorized" (`host_tools.rs` ~1830).
14. **A card's outside action, when the check has a VAM fault.** The stored reason would read `policy_denied` for the new codes (`outside_action_confirm.rs:925`). *Rec:* use the existing value `tool_failed`; no new value.
15. **Small tightenings the design implies but does not name.** The raw error is also kept out of the journal detail, because a replay shows it to the model (TU-R307). `run_step` keeps the inner call's reason (TU-R306). `post_message` and `show` follow the same rules (TU-R311, TU-R333). -0.0 is sent as 0 (TU-R327). *Rec:* yes to all four.

## Requirements

### A. True reasons: vamd

**TU-R300** WHEN the security check stops a call because VAM could not read, write or build something it needs, THE SYSTEM SHALL answer code 13, 14 or 9 and never 7, with the decision, its record and its events unchanged.
Proves: `security::tests::a_storage_fault_in_the_check_is_not_a_policy_refusal` (new, one case per site in table 1)
Contract: `ErrorStatus.code`; a fault carries no denial details. The gate plans return one text for bad input and for faults today, so they need a typed error
Status: met

**TU-R301** WHEN the tool is not in the run's catalog, THE SYSTEM SHALL answer code 5 in both steps.
Proves: a-tool-that-is-not-here-is-not-called-a-refusal (new); `host_tools::tests::an_unknown_tool_answers_not_found` (new)
Status: met

**TU-R302** WHEN the security check says yes but the one-time token can't be made, THE SYSTEM SHALL answer code 13 and the tool SHALL not run.
Proves: `security::tests::a_yes_without_a_token_is_a_fault` (new)
Status: met

**TU-R303** WHEN the run step fails, THE SYSTEM SHALL answer code 9 only if the call is proven unsent, and code 13 for every other fault. (Q3)
Proves: `host_tools::tests::only_an_unsent_row_promises_nothing_was_sent` (new, one case per site in table 2)
Contract: one helper decides this for every site and wins over table 2. Cases include a row put back to `intended` with `attempts` 1
Status: met

**TU-R304** WHEN marking a call as sent fails, THE SYSTEM SHALL send nothing in this attempt and answer by TU-R303, so a row that already moved on gives code 13. (Q3)
Proves: `effect_path::tests::a_row_already_sent_never_reads_as_not_sent` (new)
Status: met

**TU-R305** WHEN an adapter crashes, is cancelled or loses its service after the call was marked sent, THE SYSTEM SHALL give an answer that says it may have gone through, whatever the tool's effect class. (Q5)
Proves: `host_tools::tests::a_crashed_adapter_says_it_may_have_gone_through`, `host_tools::tests::a_lost_service_answer_says_check_first` (new)
Status: met

**TU-R306** WHEN a playbook step's inner call fails, THE SYSTEM SHALL keep that call's own code and words, and SHALL use code 13 if the inner call ran and only the step record failed.
Proves: `host_tools::tests::run_step_keeps_the_inner_reason` (new)
Status: met

**TU-R307** WHEN a fault comes from storage or from VAM's own code, THE SYSTEM SHALL write the raw error to the host log only, and send a fixed sentence in `ErrorStatus.message`, in a tool's error text and in the journal detail.
Proves: `host_tools::tests::raw_storage_text_never_leaves_vamd` (new)
Status: met

**TU-R308** WHEN a stored answer is replayed, THE SYSTEM SHALL give the original result, or the existing "already tried and failed" or "Outcome unknown" text, and never "Nothing was sent".
Proves: send-interrupted-mid-call-is-not-sent-twice; effect-is-not-repeated-after-the-guest-crashes; `effect_path::tests::a_replay_never_promises_nothing_was_sent` (new)
Status: met

### B. True reasons: the agent's machine

**TU-R309** WHEN the security check answers with an error, THE SYSTEM SHALL choose the words from the code: 7 as today with the fix line, 5 NOT HERE, 3 `tool_error: invalid arguments for x: …`, and any other code NOT SENT.
Proves: denied-tool-tells-the-model-who-can-allow-it; `agent::tests::the_check_code_picks_the_words` (new)
Status: met

**TU-R310** WHEN the run step answers with an error, THE SYSTEM SHALL choose the words from the code: 7, 5 and 3 as in TU-R309, 9 NOT SENT, and any other code, 14 included, MAYBE SENT. (Q3)
Proves: `agent::tests::the_run_code_picks_the_words` (new)
Contract: a tool's own error text, with no `ErrorStatus`, passes through as today
Status: met

**TU-R311** WHEN contact with vamd is lost, THE SYSTEM SHALL answer LOST in the run step and NOT SENT in the security check. (Q4)
Proves: `agent::tests::lost_contact_says_check_first` (new)
Contract: also `post_message` and `show` (outbox.rs:327). The check's branch is `cfg(not(test))` today, so its text moves to a function a test can call
Status: met

**TU-R312** WHEN the security check fails for a carried-over call, or answers code 8, THE SYSTEM SHALL use MAYBE SENT in place of NOT SENT. (Q1, Q2)
Proves: `agent::tests::a_carried_over_call_never_promises_nothing_was_sent` (new, a restored and an approved call)
Status: met

**TU-R313** WHEN a call worked and its file can't be saved, THE SYSTEM SHALL answer MAYBE SENT. (Q7)
Proves: `agent::tests::an_unsaved_file_does_not_read_as_a_failed_call` (new)
Status: met

**TU-R314** WHEN an approved call ends with an outcome that is not known, THE SYSTEM SHALL say in the note after the approval that it may have gone through and must be checked, not that it did not happen. (Q6)
Proves: `agent::tests::the_approval_note_agrees_with_the_answer` (new)
Status: met

**TU-R315** WHEN a person says no, a question is skipped or a call waits for approval, THE SYSTEM SHALL keep today's words and path.
Proves: approval-suspends-and-resumes; a-skipped-question-lets-the-agent-carry-on; `agent::tests::a_skipped_questions_refusal_is_the_whole_result`
Status: met

**TU-R316** WHEN a text from a service holds one of VAM's fixed sentences or markers, THE SYSTEM SHALL pass it on as that service's result or error and never use it to choose a code or words.
Proves: `agent::tests::service_text_cannot_pick_the_words` (new)
Status: met

**TU-R317** WHEN one side is older than the other, THE SYSTEM SHALL still stop the call and show readable words: an old machine shows vamd's fixed sentence, and a new machine reads code 7 as today. The one message where a JSON answer is read differently is corrected in the log on the next step, as today.
Proves: `agent::tests::an_old_vamd_code_reads_as_today` (new); `thread_recorder::tests::a_mixed_version_json_answer_is_corrected` (new)
Status: met

### C. Readers of these texts

**TU-R318** WHEN a memory read or a `remember` call ends in any of the new texts, THE SYSTEM SHALL not count it on the receipt.
Proves: `memory_tool::tests::a_vam_fault_is_not_a_memory_read` (new)
Contract: `memory_tool.rs:151` looks only for `Error: Tool '` today
Status: met

**TU-R319** WHEN any other reader in table 3 sees a new text, THE SYSTEM SHALL count or mark it as the failure it was before, and the loop detector SHALL be given the same text as the model, so the same fault again and again still stops the run.
Proves: `loop_detect::tests::the_new_texts_count_as_errors`, `context_window::tests::a_failed_load_skill_is_not_loaded` (new)
Status: met

**TU-R333** WHEN `post_message` or `show` fails inside vamd, THE SYSTEM SHALL answer MAYBE SENT for a VAM fault and today's words for a refusal or bad input. (Q15)
Proves: `outbox::tests::a_failed_post_says_check_first` (new, in vam-runtime)
Status: met

**TU-R334** WHEN the check for a card's outside action has a VAM fault, THE SYSTEM SHALL store the reason `tool_failed`, never `policy_denied`; code 14 stays `effect_journal_unavailable`. (Q14)
Proves: `outside_action_confirm::tests::a_vam_fault_is_not_policy_denied` (new)
Status: met

### D. How to read on

**TU-R320** WHEN `read_file` stops at a `limit`, THE SYSTEM SHALL end with `[Truncated: showing lines A-B of N total. Read on with offset B+1.]`.
Proves: a-cut-file-says-where-to-read-on (new)
Status: met

**TU-R321** WHEN the lines `read_file` would return pass 256 KB, THE SYSTEM SHALL end at the last whole line that fits and give the note of TU-R320 for the lines really shown, also when `offset` or `limit` was set.
Proves: a-cut-file-says-where-to-read-on (new); `primitives::tests::the_next_offset_is_right_with_offset_limit_and_cap` (new)
Contract: reading on from each note gives every line once
Status: met

**TU-R322** WHEN one line is longer than 256 KB, THE SYSTEM SHALL cut it between two letters, never crash, and say how to read the rest. (Q9)
Proves: `primitives::tests::a_cut_inside_a_letter_does_not_panic` (new)
Contract: the build first reproduces the crash in VAM with this test, run through `read_file` itself on unfixed code, records the failure in the wave PR, and only then fixes it (coordinator, 2026-12-24). If it doesn't crash, the builder reports that before changing the code
Status: met

**TU-R323** WHEN `glob` or `grep` leaves matches out at 200, THE SYSTEM SHALL add `Narrow the pattern, or set path.` to its note. (Q10)
Proves: `primitives::tests::two_hundred_and_one_matches_say_how_to_narrow` (new)
Status: met

**TU-R324** WHEN the output of `run` is cut, THE SYSTEM SHALL add `Send the output to a file, then read the part you need.`, and a skill script's cut SHALL keep today's words.
Proves: `exec::tests::a_cut_run_says_send_it_to_a_file` (new)
Status: met

**TU-R325** WHEN a service's result is cut and no file was saved, THE SYSTEM SHALL say `Ask for less, such as a filter or a smaller page.`, and with a saved file SHALL add nothing.
Proves: host-tool-output-fits-frame; `agent::tests::a_cut_result_without_a_file_says_ask_for_less` (new)
Contract: replaces `re-run or write results to notes/`. The older note for a result cleared from the conversation (agent.rs:4146) stays
Status: met

**TU-R326** WHEN several big results are cut to fit the context, THE SYSTEM SHALL add `for a file, use offset and limit` to today's note, and SHALL never leave part of another note or a wrong offset in the text. (Q11)
Proves: `compaction::tests::a_round_cut_keeps_the_next_offset_right` (new)
Status: met

### E. Whole numbers

**TU-R327** WHEN vamd sends arguments to a connected MCP service or writes the JSON body of a skill's web call, THE SYSTEM SHALL write a number with no fraction as a whole number, at any depth, if its size is 9,000,000,000,000,000 or less, and -0.0 as 0.
Proves: a-connected-service-gets-whole-numbers (new); `host_tools_http::tests::a_web_call_sends_whole_numbers` (new)
Contract: every other number is unchanged; covers a repeated call and a card refresh
Status: met

**TU-R328** WHEN a skill's script gets its arguments on stdin, THE SYSTEM SHALL use the same rule.
Proves: a-skill-script-gets-whole-numbers (new); `exec::tests::stdin_has_whole_numbers` (new)
Status: met

**TU-R329** WHEN the fingerprint of the arguments, the effect key or a saved choice is worked out, THE SYSTEM SHALL use the numbers as before TU3.
Proves: `host_tools::tests::the_args_digest_is_unchanged` (new, fixed digests made before the change)
Contract: `struct_to_json` in host_tools.rs also feeds the digest, so it does not change; convert a copy at the send. `struct_to_json` in vam-spec/src/harness.rs does not change either
Status: met

### F. JSON answers

**TU-R330** WHEN a reply has no real tool call and holds a JSON object whose only tool key is `name`, THE SYSTEM SHALL take it as a call only if the name is a tool sent with that request or the object has tool inputs. (Q12)
Proves: a-json-answer-with-a-name-is-an-answer (new); `text_tool_calls::tests::a_name_alone_is_not_a_call` (new, with fenced JSON and lists)
Status: met

**TU-R331** WHEN the object has the key `tool` or a `cmd` list, THE SYSTEM SHALL take it as a call, as today.
Proves: the existing `extract_tool_calls_from_text` tests in agent.rs (~4806-4935)
Status: met

**TU-R332** WHEN the agent's machine and vamd read the same reply, THE SYSTEM SHALL use one shared check with the same tool list, held-back tools included, so the saved conversation has the same calls or the same answer. (Q12)
Proves: `thread_recorder::tests::a_json_answer_is_recorded_as_an_answer`, `thread_recorder::tests::both_sides_use_the_list_the_guest_sent` (new)
Contract: callers are agent.rs 938, 943, 1011, 1976; thread_recorder.rs 2030; broker.rs 2116
Status: met

## Failure sites and their words

"Stays" means today's words. In table 1, TU-R312 turns NOT SENT into MAYBE SENT for a carried-over call. In
table 2, "9 or 13" means 9 if the call is proven unsent, else 13.

### Table 1. Security check

| Site (security.rs unless named) | Today | After | Words |
|---|---|---|---|
| 1159 call id already used by another call | 7 | 9 | NOT SENT |
| 1260 tool not in catalog | 7 | 5 | NOT HERE |
| 1282 catalog can't be read | 13, raw text | 13 | NOT SENT |
| 1352 script doesn't match its release | 7 | 7 | stays |
| 1374 arguments can't be read | 3 | 3 | invalid arguments |
| 1422 owner's access was removed | 7 | 7 | stays |
| 834, 1615 permission target can't be read | 7 | 13 | NOT SENT |
| 834 tool has no permission target | 7 | 7 | stays |
| 1528 playbook guard state can't be read | 7 | 13 | NOT SENT |
| 1806, 1821 and every gate from 2602 to 3411: the pause can't be saved, there is no lease, or a card or proposal can't be saved | 7 | 13 | NOT SENT |
| Gate plans: "run spec unavailable", "could not be checked" (playbook_activation.rs 235-253 and the ask, delegate, background and reply gates) | 7, raw text | 13 | NOT SENT |
| Gates that refuse bad arguments or a limit | 7 | 7 | stays (Q8) |
| 2254, 2529 journal row can't be opened | 14 | 14 | NOT SENT, only the words change |
| 2507 pause for a lost connection can't be saved | 13 | 13 | NOT SENT |
| 2382, 2545 waiting for approval | 9, suspended | same | stays, own path |
| 2361 token can't be made | yes, no token | 13 | NOT SENT |
| 2399 rule, person or limit said no | 7 | 7 | stays |
| connector_park.rs 305 connector really off | 7 | 7 | stays |
| connector_park.rs 139, 173 connector can't be read | 7 | 13 | NOT SENT |
| brokers.rs 471 session's run, and 419 App state, can't be read | 7 | 13 | NOT SENT |
| connector_park.rs 354 session's owner can't be read | 7 | 13 | NOT SENT |
| brokers.rs 465 session doesn't match the run | 7 | 7 | stays |
| brokers.rs 385 replayed answer too big | 8 | 8 | MAYBE SENT (Q2) |
| pep.rs 74 arguments can't be read in the machine | "authority" text | none | invalid arguments |
| pep.rs contact lost, agent.rs 1465 | "authority" text | none | NOT SENT (Q4) |
| Same two, for a call already approved (agent.rs 3610) | task fails | same | stays |

### Table 2. Run step

| Site (host_tools.rs unless named) | Today | After | Words |
|---|---|---|---|
| 709 no token; 721 catalog can't be read; 726 not run by vamd | 7 | 9 or 13 | NOT SENT or MAYBE SENT |
| 715 not in catalog | 7 | 5 | NOT HERE |
| 742 token malformed, mismatched or expired; token store can't be read | 7 | 9 or 13 | NOT SENT or MAYBE SENT |
| 742 token already used | 7 | 13 | MAYBE SENT |
| brokers.rs ~605 session's run, and ~613 App state, can't be read | 7 | 13 | MAYBE SENT |
| The same two, a real mismatch or a shared App's limit | 7 | 7 | stays |
| 775 journal row can't be read, or is missing | 14 "not sent" | 13 | MAYBE SENT |
| 775 effect key secret is missing | 14 | 9 or 13 | NOT SENT or MAYBE SENT |
| 778 row belongs to other arguments | 7 | 13 | MAYBE SENT |
| 802 adapter doesn't match; 1364 unknown adapter | 7 | 9 or 13 | NOT SENT or MAYBE SENT |
| 816 secret not set | tool's error | same | stays |
| 838 caller can't be stamped | raw text | 9 or 13 | NOT SENT or MAYBE SENT |
| 1370, 3566, 4336 marking as sent fails | 14, or marker as text | 9 or 13 | NOT SENT or MAYBE SENT |
| MCP and broker: storage fault before the mark | raw text | 9 or 13 | NOT SENT or MAYBE SENT |
| MCP and broker: not approved, no endpoint | tool's error | same | stays |
| Broker can't be reached before the mark | tool's error | 9 or 13 | NOT SENT or MAYBE SENT |
| Broker grant can't be made, after the mark (settled "nothing left") | tool's error | 13 | MAYBE SENT (its row has an attempt) |
| 480-489 adapter crashed or was cancelled | plain error | 13 | MAYBE SENT |
| Web call, MCP or broker: timeout, broken reply, lost broker | hint only on some MCP errors | service's error | ends "It may have gone through…" (Q5) |
| Service refused or failed with an answer | service's error | same | stays |
| VAM's own tools (delegate, background, ask, reply, note, page, step, playbook): storage fault | raw text | 13 | MAYBE SENT |
| The same tools: a real refusal or bad input | tool's error | same | stays |
| 1681-1925 `run_step`, inner call failed | code lost | inner code | the inner call's words |
| 1681-1925 `run_step`, step record fails after the inner call ran | raw text | 13 | MAYBE SENT |
| brokers.rs 385 answer too big for a frame | 8 | 8 | MAYBE SENT |
| pep.rs 908 any contact failure, also before the request is written | raw text | none | LOST |
| outbox.rs (machine) 327 `post_message`, `show`: contact lost | raw text | none | LOST |
| outbox.rs (machine) 312, 315, 325 never asked, no token, not supported | tool's error | same | stays |
| outbox.rs (vamd) 183-209, 375-388: storage fault | raw text | 13 | MAYBE SENT |
| Memory, earlier-thread and run-recall reads: any fault | `memory_unavailable:`, `threads_unavailable:` | same | stays |
| agent.rs 4014 result's file can't be saved | plain error | none | MAYBE SENT (Q7) |
| agent.rs 1704 yes, but no token | "requires a token" | none | as a check fault: NOT SENT, or MAYBE SENT if carried over |
| Replay: worked / failed / unknown | effect_path.rs texts | same | stays |

### Table 3. Readers

| Reader | Change |
|---|---|
| memory_tool.rs:151, receipt count | must also skip `tool_error:` (TU-R318) |
| agent.rs:1322, text given to the loop detector | give it the real answer |
| context_window.rs:189, skills already loaded | also treat `Error:` as failed |
| agent.rs:3440, note after an approval | TU-R314 |
| broker.rs:1408, console trace | also mark `Error:`; trace only |
| outside_action_confirm.rs:925, code 14 or "policy_denied" | TU-R334 |
| loop_detect.rs:55, agent.rs:4404, provider.rs:1516 | none: all new texts start `Error:` or `tool_error:` |
| effect_path.rs:560, host_tools.rs 630 and 659, effect_reconcile.rs:385, web_sources.rs:367, connector_park.rs:378 | none: they read the error field or code 7 |
| host-tool-output-fits-frame, "Outcome unknown" and "not sent again" scenarios | none: those words stay |

## Test first

Each test must fail on today's code, for this reason. The `read_file` crash comes first (TU-R322):

| Test | Fails today because |
|---|---|
| `primitives::tests::a_cut_inside_a_letter_does_not_panic` | byte 262,144 is inside `é` or `अ`, and `truncate` at primitives.rs:405 panics |
| `primitives::tests::the_next_offset_is_right_with_offset_limit_and_cap` | the size cut removes the limit note, and no offset is named |
| `security::tests::a_storage_fault_in_the_check_is_not_a_policy_refusal` | code is 7 |
| `agent::tests::the_check_code_picks_the_words` | code 13 reads "denied by security policy" |
| `host_tools::tests::only_an_unsent_row_promises_nothing_was_sent` | every site is 7, and an unreadable row says "not sent" |
| `host_tools::tests::a_crashed_adapter_says_it_may_have_gone_through` | no hint in the text |
| `agent::tests::lost_contact_says_check_first` | reads `host execute failed` |
| `agent::tests::the_approval_note_agrees_with_the_answer` | says "the action did not happen" |
| `memory_tool::tests::a_vam_fault_is_not_a_memory_read` | a `tool_error:` text is counted |
| `compaction::tests::a_round_cut_keeps_the_next_offset_right` | the note is lost or cut in half |
| a-tool-that-is-not-here-is-not-called-a-refusal | reads "denied by security policy" |
| a-connected-service-gets-whole-numbers, a-skill-script-gets-whole-numbers | 5.0 arrives |
| a-json-answer-with-a-name-is-an-answer | "Asha" is called as a tool |

Guards, which pass before the change and must still pass after: `the_args_digest_is_unchanged`,
`a_replay_never_promises_nothing_was_sent`, `an_old_vamd_code_reads_as_today`, and the tests of TU-R315. Every
other new test is also written first and must fail first.

New scenarios (6 at most, all `needs: process`, mock model, `pending` first): the four above that are not
unit tests, and a-cut-file-says-where-to-read-on. The one for a connected service needs
`mock-linear-server` to record its arguments, which it doesn't do yet (crates/vam-e2e/src/connectors.rs). The e2e runner can't break vamd's storage, so
host faults are proven by unit tests. `test_read_file_byte_truncate_keeps_skills_stamp` checks the old
size note and changes with TU-R322.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-24 | TU-R314 | A | builder | TU3 | An approved call that ends in a tool's or service's own error: the note no longer says the action did not happen. It says to check first if that error says so, and otherwise to tell the user it was not done and why |
| 2026-12-24 | TU-R322 | A | builder | TU3 | A line that only fails to fit after a cut reads `[Truncated: line N is too long to show whole here. …]`. Both one-line notes name the next offset when lines follow (TU-R321) |
| 2026-12-24 | TU-R300 | A | builder | TU3 | `start_playbook`, `request_reply`, `choose_route` and the harness switches with a run spec that can't be read are faults; both were hidden as a refusal |
| 2026-12-24 | TU-R333 | A | builder | TU3 | A post is a VAM fault for codes 9, 13 and 14; the rate limit (8) and refusals keep today's words |
| 2026-12-25 | TU-R303 | A | builder, after the review | TU3 | VAM's own journaled tools (hand-off, background job, ask, reply, decline, gap note) never mark their row as sent, so their row proves nothing: a fault is always code 13 |
