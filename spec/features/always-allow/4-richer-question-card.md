---
feature: Always allow and Allow for this run
code: AA
lane: always-allow (branch feat/always-allow, VAM and Squrell-App)
phase: AA4
title: The richer question card
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan
approved_at: 2026-12-24
design: design/always-allow.md (section 4, the `vam.question` row of section 6, sections 8 and 10, phase line AA4 in section 11)
depends_on: none
tracker: .cursor/workstreams/always-allow.md (made at /build)
requirement_ids: AA-R400 to AA-R449
new_routes: []
changed_routes:
  - GET /v1/approvals and GET /v1/approvals/{id} carry the new card fields inside `requestedArgs.data` of a question (approved by Roshan 2026-12-24)
  - POST /v1/approvals/{id}/decide takes the person's own words as `answer` when the card has `options`; decision 2 on a question means Skip and the run goes on (approved by Roshan 2026-12-24)
repos:
  - VAM
  - Squrell-App
locked_decisions_relied_on:
  - Design sections 4, 6 and 10 (Roshan 2026-12-24): the five card fields; own words with `options`; a skipped question does not stop the run
  - Jig decision 14: a card with only `choices` still takes only one of them
  - Design section 8: a question nobody answers expires and the run fails, as today
---

# AA4: The richer question card

Notes: read against VAM `feat/always-allow` at `7a3adb8` (code of main `51058d0`) and Squrell App
main `c374a85`.

## Intent

When an agent asks you something, the card says why, lists two to four options with what happens in
each, marks the one the agent recommends, and always lets you write your own words or skip. After a
skip the agent carries on with the rest and leaves the risky step alone.

## Out of scope

- The agent noticing a riskier call, remembering answers, and runs with nobody there (AA5).
- The same layout on approval, proposal and playbook cards, and the `instructions` field on a denied
  tool (AA6). AA4 does not need it: own words on a question travel in `answer`.
- Links, file previews and formatted text on cards; the rich layout in Slack.
- Any new route, tool, card type, Jig component or decision value.
- Picking an option or writing own words through the SDK: its `decide` only approves or rejects, as today.

## How Skip works today

"Decline to answer" sends decision 2 (`REJECTED`) to the decide route. VAM then resumes the run as a
denied tool: it adds "The user denied your tool request..." and the agent's loop turns tools off, so
it can only finish. AA4 resumes a skipped question like an answered one.

## Decided by the owner

Roshan approved the recommended answers on 2026-12-24.

1. **One press on an option sends it.** There is no Submit button. (AA-R416)
2. **After a skip, the agent never asks the same question again in that run.** After three skips in a
   row, it asks no more questions in that run. (AA-R410)
3. **A playbook that can't finish because of a skip gets one more try,** then the run fails and names
   the missing steps, as today. (AA-R411)
4. **Slack takes an option only.** Own words and Skip are in the app. (AA-R414)

## Requirements

All named tests are new unless marked existing.

"Options card" is a `vam.question` with `options`. "Plain card" is one without.

### The card's data (VAM)

**AA-R400** WHEN an agent calls `ask_user` with any of the new fields within their limits THE SYSTEM
SHALL open the question and give clients the fields exactly as the agent wrote them.
Proves: a-question-with-options-takes-an-option-or-own-words (new); unit test `question_data_takes_the_new_fields`
Contract: `data` = `question` (as today, 1 to 2,000 characters) and optional `context` (1 to 800),
`points` (1 to 5 strings of 1 to 200), `options` (2 to 4 of `{label 1 to 75, detail 1 to 200, good? 1 to
120, bad? 1 to 120}`), `recommended` (an option's label), `recommendedReason` (1 to 200). No other
fields. The whole `data` stays at most 16 KB, as today. Slack can't send back an option over 75.
Status: met

**AA-R401** WHEN the data has both `choices` and `options`, two options with the same label (ignoring
case and outer spaces), a `recommended` that is not exactly one option's label, only one of `recommended` and
`recommendedReason`, a new text field that is only white space, or breaks a limit of AA-R400, THE SYSTEM SHALL
open no question and tell the agent which field to fix.
Proves: a-question-card-with-a-wrong-shape-is-not-shown (new); unit test `question_data_rules` (one case per rule)
Contract: tool result `invalid data for vam.question: <path>: <reason>...`, as today
Status: met

**AA-R402** WHEN a person answers an options card THE SYSTEM SHALL accept any text of 1 to 4,000
characters that is not only white space, an option's label or their own words, and give it to the agent
unchanged.
Proves: a-question-with-options-takes-an-option-or-own-words (new); unit test `options_take_a_label_or_own_words` (blank and too long are refused, the question stays open)
Contract: decide body `{"decision": 4, "response": {"answer": "<text>"}}`; tool result `{"answer": "<text>"}`
Status: met

**AA-R403** WHEN a plain card is asked or answered THE SYSTEM SHALL work as today: with `choices` only a
listed choice is accepted, without them any text.
Proves: question-waits-for-an-answer-and-resumes, decision-on-a-warm-session-resumes-once (both existing); unit test `question_data_and_result_rules` (existing)
Status: met

**AA-R404** WHEN a client that does not know the new fields reads an options card THE SYSTEM SHALL still
give it the question and a list it can offer, with nothing it read before moved or renamed.
Proves: unit test `an_options_card_keeps_the_old_shape`. An older app itself is not run in CI
Contract: `kind`, `approvalMessage` (the question) and `requestedArgs {jig, data}` as today; option
names at `data.options[].label`; `data.choices` is absent
Status: met

### What the agent is told (VAM)

**AA-R405** WHEN `ask_user` is offered to an agent THE SYSTEM SHALL tell it in the tool's description how
to fill the card: short plain words; enough background to decide without reading the chat; two to
four `options` for a decision, each with what happens; recommend one, with the reason, when it has a
view; follow the person's own words; and expect a skip.
Proves: unit tests `ask_user_says_how_to_fill_the_card`, `ask_user_declares_the_card_on_data_and_shows_a_filled_one`. How well models follow it is Unproven here (AA5 brings the test set)
Status: met

### Skip (VAM)

**AA-R406** WHEN a person skips an agent's question THE SYSTEM SHALL resume the run with the skip as the
result of `ask_user` (whichever card it used), with the agent's tools still on and no message telling it
to stop.
Proves: a-skipped-question-lets-the-agent-carry-on (new); a-request-missing-a-key-detail-is-asked-first (changed); unit test `a_skip_resumes_like_an_answer`
(both ask cards; the result is there and "denied your tool request" is not). That a real model leaves the
risky step alone is Unproven here (AA5 brings the test set)
Contract: tool result `{"skipped": true, "note": "The person skipped this question and gave no answer.
Do not ask it again. Carry on with the parts that do not need it. If a step can't be undone or needed
their OK, do not do it. For a small detail, use a sensible default. In your final answer, say what you
left out or assumed."}`
Status: met

**AA-R407** WHEN any client sends decision 2 on a question (the app, an older app's "Decline to answer",
`vam run answer --decline`, the SDK's `decide` with "reject") THE SYSTEM SHALL treat it as a Skip, record
it as today (decision `REJECTED` on the approval and the receipt, with who and where) and not pass the
automatic reason to the agent. The record can't tell a Skip from an older "Decline to answer"; that is accepted.
Proves: unit tests `every_client_skips_the_same_way`, `declining_answers_the_user_declined_to_answer` (existing)
Status: met

**AA-R408** WHEN a question expires, or the person stops the run, THE SYSTEM SHALL end the run as today
and never treat it as a Skip; a Skip sent after that is refused.
Proves: unit test `only_a_press_is_a_skip` (expired: decision `EXPIRED`, run failed; stopped: question `CANCELLED`, run ended as a stop does today; both: no resume)
Status: met

**AA-R409** WHEN a tool call is denied or an agent's proposed change is turned down THE SYSTEM SHALL
tell the agent to wrap up, as today.
Proves: a-denied-delegation-starts-nothing, a-request-needing-a-missing-tool-proposes-the-change (both existing); unit test `a_denied_resume_keeps_the_conversation_and_answers_the_real_call` (existing)
Status: met

**AA-R410** WHEN an agent asks a question the person already skipped in that run (same `question` text,
ignoring case and outer spaces), or asks any question after three skips in a row, THE SYSTEM SHALL open
no card and tell the agent to go on without asking; an answer sets the count back to zero. VAM counts
from the run's saved questions, so a pause or restart changes nothing.
(Decision 2)
Proves: a-skipped-question-is-not-asked-again (new); unit test `three_skips_in_a_row_end_the_questions`
Contract: refused tool result `The person skipped this. Do not ask again in this run; carry on without it.`
Status: met

**AA-R411** WHEN a playbook run whose question was skipped tries to finish with steps missing THE SYSTEM
SHALL send it back once, naming the steps, and at the next finish end the run as failed and name them,
unless fewer steps are missing than the last time. (Decision 3)
Proves: rejected-question-ends-the-run-within-three-turns (changed); unit test `a_skip_gets_one_more_try_at_the_playbook`
(also with a gate pause between the skip and the finish)
Contract: the earlier try is read from the conversation saved with the run; the turn limit still holds
Status: met

**AA-R412** WHEN a gate and a question are decided together and the question is skipped THE SYSTEM SHALL
resume the run once and tell the agent both; every note about a skipped question says "skipped", never
"turned down" or "denied", and none tells the agent to stop.
Proves: unit test `a_skip_and_a_gate_are_one_resume` (either one first, and a late Skip)
Status: met

**AA-R413** WHEN a run that paused on a question before the upgrade is skipped after it THE SYSTEM SHALL
carry on as in AA-R406, also when the run keeps its older guest image.
Proves: unit test `a_skip_needs_nothing_new_in_the_guest` (the resume uses only `hitl_resume` and `hitl_answer`, never `hitl_denied`). No scenario: the test node has one image only
Status: met

### Slack (VAM)

**AA-R414** WHEN an options card goes to Slack THE SYSTEM SHALL offer the option names as the pick list
that `choices` use today, with Send and the link to the app. (Decision 4)
Proves: unit test `an_options_card_is_a_pick_list_in_slack`
Status: met

**AA-R415** WHEN a question with new fields goes to Slack THE SYSTEM SHALL write under the agent's label,
as plain text, the question, background, points, and each option with its letter, detail, good and bad
point and "Recommended" with the reason; text that does not fit is cut in this order:
background, points, good and bad points, details, reason, then the end of the question. Option names and
"Recommended" always stay, and the text says that the rest is in the app.
Proves: unit tests `slack_text_has_background_and_options`, `long_slack_text_keeps_every_option_name` (every field at its limit, and text full of `&`)
Contract: at most 2,500 bytes for a question (other agent text stays at 1,024), and the message section within Slack's 3,000 characters, counted after `&`, `<` and `>` are escaped
Status: met

### The card in the app

**AA-R416** WHEN an options card is open in the chat THE SYSTEM SHALL show, in this order: the chat's
title as the sidebar shows it, in small grey text (left out when the app doesn't have it), the question in bold, the background, the points as
bullets, the options lettered from A, and a last lettered row with the box "Ask or answer in your own
words" and Skip. Pressing an option sends its label. (Decision 1)
Proves: vitest `HitlActionCard.question.test.tsx` "shows the parts in order", "one press sends the option"
Status: met

**AA-R417** WHEN an option has a detail, good or bad point, or is recommended THE SYSTEM SHALL show the
detail in grey, the good point with a plus, the bad point with a minus, and a "Recommended" badge with
the reason below it, all readable by a screen reader, and never select or move the option.
Proves: vitest `HitlActionCard.question.test.tsx` "marks good, bad and recommended", "nothing is chosen for you"
Status: met

**AA-R418** WHEN the person writes own words THE SYSTEM SHALL send them with Enter or a Send button that
shows once there is text (Shift+Enter makes a new line), and stop at 4,000 characters.
Proves: vitest `HitlActionCard.question.test.tsx` "sends own words", "blank words cannot be sent"
Status: met

**AA-R419** WHEN an option, own words or Skip is sent THE SYSTEM SHALL lock the card, show the run as
working again, and then show "You answered this question" or "You skipped this question", never
"Denied", until the agent's answer replaces the card as today; if sending fails, the card opens again with the error and the words still in the box.
Proves: vitest `HitlActionCard.question.test.tsx` "a skip is not a denial", "a failed send keeps the words"; `WorkspaceChatContext.test.tsx` "a skipped question resumes the run"; `approvals.test.ts` "decision 2 on a question is skipped"
Contract: Skip is `{"decision": 2, "rejectionReason": "Denied by user"}`, as "Decline to answer" sends today
Status: met

**AA-R420** WHEN the app shows a plain card, from an older or a new VAM, THE SYSTEM SHALL keep today's
choices or text box, with "Decline to answer" now named "Skip" and no own-words box beside `choices`; and
when it can't read the new fields it shows the question, a text box and Skip.
Proves: vitest `HitlActionCard.question.test.tsx` "plain cards work as before", "an unreadable card can still be answered"
Status: met

**AA-R421** WHEN a question is opened from the notifications drawer THE SYSTEM SHALL show the same card
with the same actions, and the question once.
Proves: vitest `NotificationsPanel.test.tsx` "a question has options, own words and skip"; `vamNotifications.test.ts` "keeps the new question fields"
Status: met

**AA-R422** WHEN any text of the card holds HTML, Markdown or a web address THE SYSTEM SHALL show it as
plain characters, with nothing to press and nothing loaded.
Proves: vitest `HitlActionCard.question.test.tsx` "agent text is plain text"
Status: met

### Both repos

**AA-R423** WHEN AA4 ships THE SYSTEM SHALL have the same `question.json` in both repos and give the same
result for the same card and answer in VAM's checker and the app's.
Proves: vitest `specDigest.test.ts` (the pinned digest is VAM's new `catalog_digest()`), `check.test.ts` with new cases in `parity.json`; the same cases in `crates/vam-spec/src/jig/tests.rs`
Contract: the rules of AA-R401 and AA-R402 are in both checkers; the `ir` part of `question.json` does not change
Status: met

**AA-R424** WHEN AA4 ships THE SYSTEM SHALL describe the fields, own words and the new meaning of
decision 2 on a question in `docs/api/openapi.yaml`, the Jig, inbox/outbox and notifications pages, the
SDK README and the help of `vam run answer --decline`.
Proves: Unproven (docs text; the docs CI check covers the build and links)
Status: met

## Scenarios

New:

- `a-question-with-options-takes-an-option-or-own-words`: the agent asks twice with options. The person picks one, then writes own words. Blank text is refused.
- `a-question-card-with-a-wrong-shape-is-not-shown`: the agent recommends an option that isn't there, gets the error, corrects it, and only one question opens.
- `a-skipped-question-lets-the-agent-carry-on`: the person skips; the agent writes the other file, leaves the asked step alone, and the run succeeds. Expected to fail today.
- `a-skipped-question-is-not-asked-again`: the agent repeats the skipped question; no second card opens and the run ends.

Changed:

- `rejected-question-ends-the-run-within-three-turns`: the run still ends as failed and names the missing step, but after one "finish is incomplete" message, not none. Its text, mock rules and "absent" check change.
- `a-request-missing-a-key-detail-is-asked-first`: the mock's last reply now follows the skip result, not "denied your tool request". The checks stay. As benchmark task `tr2-route-ask`, a real model may now take more turns than the 2 it checks, so /build runs it on a real model.

The unit test `a_denied_call_ends_a_playbook_run_at_the_first_incomplete_finish` moves to a denied tool.

## Release notes

- The guest image must be rebuilt with this release (AA-R405, AA-R411). The desktop app's Rust
  code passes the decide body through and does not change.
- Older app, new VAM: the chat shows the options as plain buttons, without background or own words. The
  older notifications drawer shows only the question and a text box; what is typed counts as own words.
- New app, older VAM: agents never send the new fields, and Skip still makes the agent wrap up.
- Known limit: a playbook run paused before the upgrade keeps its older guest image, so its turn limit
  ends it, not AA-R411.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AA-R408 | A | build thread | AA-4 W2 | Proof line only: a stopped run ends as failed, "stopped by user", today; the requirement is unchanged |
| 2026-12-25 | AA-R405 | A | the coordinator, for Roshan | fix/tool-use | Proof line only: the card's schema now sits on the `data` input, not in the description, and the description shows one filled card. On Haiku 5.5 (task `tr2-route-ask`, 20 tries) 11 first calls sent the pasted schema and were refused, and 6 tries passed; with this change none were refused and 17 passed. What the description must say, the accepted cards, their limits and AA-R401's refusal text are unchanged |
