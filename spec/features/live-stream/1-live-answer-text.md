---
feature: Live answers in the chat
code: LS
lane: live-stream (branch feat/live-stream)
phase: LS1
title: VAM sends live answer text
status: approved
approved_by: Roshan (owner), decision card in thread "Spec live answer text in VAM (LS1)", 2026-12-24 18:45Z
approved_at: 2026-12-24
design: design/live-stream.md (sections 3 to 8, phase line LS1 in section 9, questions 1 to 4)
depends_on: none
tracker: .cursor/workstreams/live-stream.md (made at /build)
new_routes: []
changed_routes:
  - GET /v1/stream gains the `reply.delta` message, fields `reply`, `at`, `text` (approved by Roshan 2026-12-24)
locked_decisions_relied_on:
  - T5 (Roshan 2026-12-09): one resumable stream; polling stays as the fall-back
  - Own runs only (TB-R40): a person gets their own runs, never a shared App's
  - Cut to streaming only (Roshan 2026-12-24 18:43Z, design question 4): how agents and VAM read JSON tool calls does not change
  - Design question 3 (Roshan 2026-12-24): agents that finish with `task_complete` have no live final answer for now
---

# LS1: VAM sends live answer text

Notes: read against VAM `feat/live-stream` at `dfcec79` (same code as main `51058d0`).

## Intent

While the model writes the main answer of a chat run, the person who started the run gets the new
words on their open `GET /v1/stream`. Secrets are masked, helper text and tool calls stay out, and
nothing extra is saved. The agent, its image and VAM's log do not change.

## Out of scope

- Showing the text in the web app (LS2) or the desktop app (LS3).
- A live final answer for agents that finish with `task_complete`; text they write before it is live.
- Any change to when JSON in an answer counts as a tool call (its own later task).
- Masking saved answers (separate follow-up).
- Live text for pages, job steps, the CLI and shared Apps.

## Requirements

"Live text" is the text sent in `reply.delta`. A "reply" is the answer to one model request; a run
can have many.

### The message

**LS-R1** WHEN the model writes text in the main conversation of a chat run THE SYSTEM SHALL send the
new text at the stream's next look (every 250 ms), while the reply is still being written, as a
`reply.delta` message with no `id`; only text held back under LS-R9 or LS-R12 waits longer.
Proves: an-answer-arrives-live-while-it-is-written; unit test `reply_delta_has_no_id`
Contract: `event: reply.delta`, `data` `{"runId": "<run urn>", "payload": {"reply": <n>, "at": <n>, "text": "<words>"}}`
Status: pending

**LS-R2** WHEN a piece of a reply is sent THE SYSTEM SHALL set `at` to the number of UTF-16 code units
of that reply's live text that come before the piece, so that the pieces join with no gap and no
overlap.
Proves: an-answer-arrives-live-while-it-is-written; unit test `at_counts_utf16_units` (accents, emoji)
Contract: `at` is a whole number; `0` is the beginning of the reply
Status: pending

**LS-R3** WHEN the model starts another reply in the same run, a retry or a repeated request included,
THE SYSTEM SHALL give its live text a `reply` number that is larger than every earlier one of that run
and no larger than 2^53 - 1.
Proves: text-before-a-tool-call-arrives-before-the-tool-step; unit test `each_reply_gets_a_larger_number` (next round, retry after a failure, two replies in the same millisecond, after a node restart)
Contract: `reply` is a whole number; a different number is a different reply
Status: pending

**LS-R4** WHEN more than 16 KB (UTF-8 bytes) of live text is waiting THE SYSTEM SHALL send it as
several messages of at most 16 KB of `text` each, never cutting a character in two.
Proves: unit test `long_text_is_split_on_characters`
Contract: `text` is at most 16 KB
Status: pending

### Whose text

**LS-R5** WHEN a run belongs to another person or to a shared App, or was not started by a person
(helper agent, background job, schedule, trigger, report, colleague request, card refresh), or when
VAM cannot tell, THE SYSTEM SHALL send none of its live text.
Proves: a-helper-agents-text-is-not-live, a-stream-never-shows-another-persons-run (existing); unit test `live_text_only_for_runs_the_person_started` (one case per kind of start, a shared App, an unreadable run)
Status: pending

### What is never sent

**LS-R6** WHEN a model request is not one VAM recorded as part of the run's main conversation, or it
carried a label that VAM did not accept, THE SYSTEM SHALL send none of its reply; this covers
summaries, advisor, judge, job steps and a request VAM could not record.
Proves: job-steps-and-reasoning-are-never-live; unit test `only_recorded_main_replies_are_live` (one case per kind, plus a failed log write and a refused label)
Status: pending

**LS-R7** WHEN the model returns reasoning or a native tool call THE SYSTEM SHALL send neither the
reasoning nor the call's name or arguments as live text.
Proves: job-steps-and-reasoning-are-never-live, text-before-a-tool-call-arrives-before-the-tool-step; unit test `reasoning_and_native_calls_are_not_live`
Status: pending

**LS-R8** WHEN live text is made or sent THE SYSTEM SHALL keep it in memory only and write no copy of
it to the database, logs, receipts or usage; the answer itself is saved as today.
Proves: unit test `live_text_is_never_stored` (a marker in a reply that fails halfway is in none of them)
Status: pending

### Secrets

**LS-R9** WHEN a reply holds a secret stored for the organisation or for the run's owner, of any kind,
THE SYSTEM SHALL send exactly the text that `SecretRedactor` gives for the whole reply (`***` in place
of each form of the secret it finds), however the model cuts the text into pieces, holding back
unclear text until it is clear or the reply ends.
Proves: a-stored-secret-in-a-live-answer-is-masked; unit test `any_cut_gives_the_same_masked_text` (random cuts: the joined live text equals the masked whole text, and nothing sent is taken back)
Status: pending

**LS-R10** WHEN a reply starts THE SYSTEM SHALL read the current secret values for masking without
changing when a secret was last used and without recording a secret access.
Proves: unit tests `a_rotated_secret_is_masked_in_the_next_reply`, `reading_for_masking_leaves_no_trace`
Status: pending

**LS-R11** WHEN any of those secrets cannot be listed or decrypted THE SYSTEM SHALL send no more live
text for that run, and the run goes on as today.
Proves: unit test `unreadable_secret_means_no_live_text`
Status: pending

### JSON and tool calls

**LS-R12** WHEN a JSON object starts in a reply THE SYSTEM SHALL send it live as it is written, unless
its first key is one that tool calls use (`name`, `tool`, `cmd`, `tool_input`, `arguments`, `args`,
`parameters`), in which case it waits until the object is complete, then sends it if VAM's current
check does not read it as a tool call, and otherwise holds back that JSON and the text after it until
the reply ends.
Proves: a-tool-call-written-as-text-runs-and-stays-hidden; unit test `json_is_held_only_when_it_starts_like_a_call` (each first key, `{"total": 42}`, a nested object, a brace in prose, a name that comes late)
Status: pending

**LS-R13** WHEN a reply ends and JSON that was held back was not read as a tool call (it was cut off, or
the reply also has a native call) THE SYSTEM SHALL send it and the text held after it, in the order
the model wrote them.
Proves: unit test `held_json_that_is_no_call_is_sent_in_place` (cut-off JSON; a native call beside it; text after the JSON)
Status: pending

**LS-R14** WHEN LS1 ships THE SYSTEM SHALL read tool calls written as text exactly as before, in the
agent and in VAM's log.
Proves: existing unit tests of the shared parser and the thread recorder, unchanged; `crates/vam-runtime` has no change in this phase
Status: pending

### Order and reconnect

**LS-R15** WHEN live text and stored events of a running run are both waiting THE SYSTEM SHALL send
first the rest of a finished reply, then the stored events, then the text of the reply still being
written.
Proves: text-before-a-tool-call-arrives-before-the-tool-step; unit test `finished_text_then_events_then_new_text` (a reply that ends between two reads, a long replay)
Contract: on a stream that stays open and keeps up, a tool step never arrives before the last text of
the reply that asked for it; a reopened stream may get the newest text before steps it missed
Status: pending

**LS-R16** WHEN a stream opens during a run, or gets `stream.reset`, THE SYSTEM SHALL send the live text
of that run's newest reply from `at` 0 and no earlier reply.
Proves: a-reopened-stream-gets-the-answer-from-its-beginning; unit test `reset_sends_the_reply_again`
Status: pending

**LS-R17** WHEN an open stream has not yet sent the end of the previous reply THE SYSTEM SHALL send that
end before the newest reply, and skip any reply older than the previous one.
Proves: unit test `slow_stream_gets_previous_then_current`
Status: pending

### Limits and end of life

**LS-R18** WHEN the live text of a reply would pass 256 KB (UTF-8 bytes, after masking) THE SYSTEM
SHALL send only the whole characters that fit and no more of that reply, and the run and its saved answer go on as today.
Proves: unit test `live_text_stops_at_256_kb`
Status: pending

**LS-R19** WHEN a run ends for any reason (finished, failed, stopped, agent revoked, Space deleted) THE
SYSTEM SHALL drop its live text from memory and send none of it afterwards.
Proves: unit test `an_ended_run_has_no_live_text` (one case per reason); stop-ends-a-running-task-cleanly (existing, works as today)
Status: pending

**LS-R20** WHEN a model reply fails before it is complete THE SYSTEM SHALL drop its live text from
memory, so that no stream gets it from then on, and show the error or the retry as today.
Proves: unit test `a_failed_reply_is_dropped` (an open stream gets no more of it, a new stream gets none)
Status: pending

**LS-R21** WHEN the token that opened a stream is revoked, expires or loses its rights THE SYSTEM SHALL
send no further `reply.delta` on it, waiting pieces included.
Proves: unit test `no_live_text_after_the_token_ends`
Status: pending

### Docs

**LS-R22** WHEN LS1 ships THE SYSTEM SHALL describe `reply.delta` in `docs/api/openapi.yaml`
(`/v1/stream`) and on the live stream page.
Proves: Unproven (docs text; the docs CI check covers the build and links)
Status: pending

## Scenarios (new)

- `an-answer-arrives-live-while-it-is-written`: a slow answer arrives in pieces, with no `id`, before the run ends.
- `text-before-a-tool-call-arrives-before-the-tool-step`: "Let me check the file" arrives in full before the tool step, and the answer after it has a larger `reply`.
- `a-reopened-stream-gets-the-answer-from-its-beginning`: the connection drops mid-answer; the reopened stream sends the same reply from `at` 0.
- `a-helper-agents-text-is-not-live`: an assistant hands work to another agent; the person gets the assistant's text live and none of the helper's.
- `job-steps-and-reasoning-are-never-live`: in a job mode run with reasoning, only the main answer arrives live.
- `a-stored-secret-in-a-live-answer-is-masked`: the model writes a stored secret slowly, in pieces; the stream shows `***` and never a part of it.
- `a-tool-call-written-as-text-runs-and-stays-hidden`: the model writes a `write_file` call as JSON text; the file is written and the JSON never arrives live.

Existing scenarios that must stay green: `the-app-stream-carries-a-runs-events-live`,
`a-dropped-stream-resumes-without-missing-events`, `a-stream-never-shows-another-persons-run`,
`stop-ends-a-running-task-cleanly`.

Test tooling: one new e2e check, `stream-text`, that joins the pieces of a reply, checks `at`, and
compares the text (equals, starts with, or never contains), optionally before a named event.

## Release notes

- No new guest image is needed: the agent does not change.
- Release the node before the app. An old app with a new node, or a new app with an old node, works as today.
- Known limits:
  - A stored secret that is an ordinary word shows as `***` live and in full in the saved answer.
  - The last words of an answer (up to 250 ms of text) may arrive only with the saved answer.
  - If the name comes late in a real tool call, a little of it may show. VAM never takes
    text back; the app removes it when the saved answer is loaded (LS2).
  - An answer that is JSON with a `name`, such as `{"name": "Asha"}`, can still be taken for a tool call, as
    today, and is then not shown live. Fixing that is its own later task.
  - A node restart loses the live text; the saved answer is not affected.
  - Reasoning is removed only when the provider sends it apart from the answer. A model that writes its
    thinking inside the answer text (`<think>` tags) shows it live, as in the saved answer today.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
