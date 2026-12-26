---
feature: Always allow
code: AA
lane: always-allow (branch feat/always-allow)
phase: AA2
title: Allow for this run, and ask every time
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan, 2026-12-24, with all recommended answers
design: design/always-allow.md (sections 2, 5 to 10, phase line AA2 in section 11)
depends_on: AA1
tracker: .cursor/workstreams/always-allow.md
new_routes: []
changed_routes:
  - POST /v1/approvals/{id}/decide takes the new `remember` value `REMEMBER_THIS_RUN` (design section 6, approved by Roshan 2026-12-24)
  - Every route that reads or writes an agent's permissions takes the new tool rule value `askEveryTime` (design section 6, approved by Roshan 2026-12-24)
locked_decisions_relied_on:
  - Design decision 1 (Roshan 2026-12-24): VAM's own card stays for words that are not yours, for the rest of that chat
  - Design decision 4 (Roshan 2026-12-24): a background job shares the choices of the main workspace
  - Design decision 5 (Roshan 2026-12-24): a reset counts at once, even in a run that is going
  - AA1 answers 1 to 6 (Roshan 2026-12-24). Answer 1 below narrows AA1 answer 1 and AA-R7 in two cases
---

# AA2: Allow for this run, and ask every time

Notes: read against VAM `feat/always-allow` at `8c7be29`.

## Intent

"Allow for this run" stops the asking for one tool until the run ends, on released agents and on your
own draft. An author can also mark a tool "ask every time": then every call gets a card, and each
"Allow once" is used up by one call.

## Out of scope

- All app and desktop work, the new button and the author's "Ask every time" setting included (AA3).
- "Ask every time" as the default for a whole agent, and commands for either value in the `vam`
  command line (later, design section 11).
- Any new route, field, table or column. Any change to the Cedar policy.
- "Deny for this run". A plain "Deny" stays as it is.

## Answered by the owner

Roshan approved all six recommended answers on 2026-12-24.

1. **In your own draft, do the buttons go away when the words in the chat may not be yours?** Design
   section 7 says yes for every card. AA1 answer 1 says drafts stay exactly as today, so there
   "Always" is still offered. One field, `alwaysOffered`, decides all three buttons, so they come and
   go together. Answer: yes. In a paused chat your draft's card is once only, so "Always" goes
   away there too. The same holds when the ask does not come from the agent's own rule (for example an
   attached policy), where neither button would stop the asking. Rules already in the draft keep
   working. This narrows AA1 answer 1 and AA-R7 in these two cases. The other way is to leave "Always"
   there, and with it a "this run" button that does nothing. Affects AA-R212, AA-R213.
2. **You allowed a tool for this run, and also pressed "Always deny" for it on another card. Which one
   wins?** The design only says that "Always deny" wins over an earlier "Allow once". Answer:
   "Always deny" wins, whichever came last. The one call that waits on the card you press still
   follows that press, as in AA-R15. Affects AA-R208.
3. **Does "Reset to ask" also end "Allow for this run" for that tool?** AA-R23 says a reset asks again
   in every run of that workspace. Answer: yes, for that tool in that workspace. It works only when
   the tool also has a saved choice to reset, because of answer 4. Affects AA-R210.
4. **Does the list of saved choices show "Allow for this run"?** The approved list has no field for a
   run, so such a row would look like "Always allow". Answer: no. It ends with the run, and you
   can end it sooner by stopping the run. Affects AA-R211.
5. **What exact words say that a tool asks every time?** Answer: `the agent's rule: asks every
   time` on the card and in the effective permissions, and `Now asks every time: ...` in release notes.
   Affects AA-R216, AA-R220, AA-R221.
6. **How does the receipt name the press?** The design says "approved for this run". Answer: a new
   value `approved-for-run` in the existing `resolution` field, beside AA1's `approved-always`. Affects
   AA-R222.

## Requirements

AA1's defined words keep their meaning: "the owner", "plain ask", "not the owner's words", "paused" and
"once only". A "saved choice", here and in AA1, means a `tool_choices` row with an empty `run_id`: an
"Always" row. A "this-run
choice" is a row in `tool_choices` with its `run_id` filled in. A run "ends" when it succeeds, fails,
is cancelled, times out, expires or is rejected. An "ask-every-time tool" is a tool for which the
agent's deciding rule is `askEveryTime`.

### Pressing "Allow for this run"

**AA-R200** WHEN the owner presses "Allow for this run" on a card that offers it THE SYSTEM SHALL save
"allow" for that workspace, run and tool, let the waiting call run, and let later calls of that tool in
that run through with no card, without giving the exact waiting call any pass that would outlive the
choice.
Proves: allow-for-this-run-holds-until-the-run-ends; unit test `this_run_press_grants_only_the_waiting_call`
Contract: `POST /v1/approvals/{id}/decide` with `remember: REMEMBER_THIS_RUN`; answer as today
Status: met

**AA-R201** WHEN `REMEMBER_THIS_RUN` comes with a decision other than approved, or with changed
arguments, THE SYSTEM SHALL answer 400, save nothing, and leave the card open.
Proves: unit tests `this_run_with_another_decision_is_400`, `this_run_with_amended_args_is_400`
Contract: 400 with `HITL_DECISION_REJECTED`, `_AMENDED` or `_SUBMITTED`, or with `amendedArgs`. A missing
decision counts as approved. All of this is how "Always allow" works today
Status: met

**AA-R202** WHEN "Allow for this run" is pressed THE SYSTEM SHALL follow the rules of AA-R3 to AA-R5
and AA-R27: the choice, the decision and the button are stored in one step, a second press keeps one
row, only the owner can press it, and no agent, App key, trigger or Slack press can. As in AA-R15, other
open cards for the same tool stay open, and each still needs its own answer.
Proves: unit tests `other_open_card_still_needs_its_answer_after_this_run`, `losing_this_run_press_saves_nothing`, `same_this_run_press_keeps_one_row`, `only_the_owner_can_allow_for_this_run`, `slack_press_cannot_allow_for_this_run`
Contract: 409 "already decided" for the losing press, 404 for another person, 403 for an App key
Status: met

**AA-R203** WHEN a card has `alwaysOffered` true THE SYSTEM SHALL accept all three extra answers on it,
and otherwise refuse "Allow for this run" as AA-R6 refuses "Always", which also holds for a card that
was opened before the node was updated to AA2. If such a draft card is in a paused chat, the press lets
its waiting call run and AA-R213 makes the next call ask.
Proves: an-ask-every-time-tool-asks-for-each-call (refused, card still open); unit tests `this_run_not_offered_is_409_with_the_reason`, `card_from_before_aa2_takes_this_run_if_it_offers_always`
Contract: 409 with the card's `lockedReason`; existing approval fields `alwaysOffered`, `lockedReason`
Status: met

### How long it holds

**AA-R204** WHEN a run pauses for a card, moves to a new session, continues after its machine or the
node restarts, or gets a message while it is working THE SYSTEM SHALL keep using its this-run choice,
because the run is still the same one.
Proves: allow-for-this-run-holds-until-the-run-ends (after a node restart and a steer message); unit test `this_run_choice_survives_a_new_session`
Status: met

**AA-R205** WHEN a run ends, however it ends, or its workspace is erased, THE SYSTEM SHALL delete its
this-run choices, keep saved choices as they are, and give a leftover row no effect.
Proves: allow-for-this-run-holds-until-the-run-ends (the next message in that chat asks); unit tests `every_way_a_run_ends_deletes_its_choices`, `leftover_this_run_row_does_nothing`, `erasing_a_space_deletes_this_run_choices`
Status: met

**AA-R206** WHEN a run with a this-run choice hands work over, starts a background job, sends a report
or creates a schedule THE SYSTEM SHALL not use that choice in the runs this starts, so each of them
asks on its own card, and a press there counts only for that run.
Proves: a-this-run-choice-does-not-reach-a-background-job; unit tests `this_run_choice_does_not_reach_a_hand_off`, `job_card_saves_for_the_jobs_own_run`
Contract: a job's press is stored with the main workspace (AA-R14) and the job's own run id
Status: met

### What it answers

**AA-R207** WHEN a call meets a this-run choice THE SYSTEM SHALL treat it like a saved "allow" in
AA-R9, AA-R10, AA-R12 and AA-R16: it answers only a plain ask, the agent's own allow or deny rule comes
first, every safety check still applies, and VAM asks when it cannot read the choices.
Proves: unit tests `this_run_choice_answers_only_a_plain_ask`, `this_run_choice_still_meets_the_safety_checks`, `unreadable_this_run_choice_asks`
Status: met

**AA-R208** WHEN a tool has both a saved "Always deny" and a this-run choice THE SYSTEM SHALL refuse
later calls with the text of AA-R11, whichever was pressed last, and let only the call that waits on a
card follow the press on that card. (Answer 2)
Proves: unit tests `saved_deny_beats_a_this_run_allow`, `this_run_press_after_always_deny_runs_one_call`
Status: met

**AA-R209** WHEN a run with a this-run choice is paused by the firm rule (AA-R16 to AA-R20) THE SYSTEM
SHALL ask with a once only card from the next call to the end of that run, also for the exact call on
which "Allow for this run" was pressed.
Proves: a-this-run-choice-pauses-after-the-run-reads-flagged-text; unit test `pause_between_card_and_this_run_press_asks_once_more`
Contract: existing approval fields `alwaysOffered`, `lockedReason`, with the AA1 reasons
Status: met

**AA-R210** WHEN a saved choice is reset THE SYSTEM SHALL also delete every this-run choice for that
tool in that workspace, so that AA-R23 holds in every run that is going. (Answer 3)
Proves: unit tests `reset_also_ends_this_run_choices`, `reset_leaves_other_tools_and_workspaces_alone`
Status: met

**AA-R211** WHEN a person reads the effective permissions or resets by id THE SYSTEM SHALL leave
this-run choices out of `savedChoices` and answer 404 for their ids. (Answer 4)
Proves: allow-for-this-run-holds-until-the-run-ends (`savedChoices` is empty during the run); unit test `this_run_row_is_not_listed_and_not_resettable`
Contract: `savedChoices` and the reset route keep their AA1 shape
Status: met

### Drafts

**AA-R212** WHEN the owner presses "Allow for this run" on a card of their own draft run that offers it
THE SYSTEM SHALL behave as AA-R200 to AA-R209 say and leave the draft unchanged, while "Always" is still
written into the draft, saved choices are still not used in draft runs, and someone else's draft run
stays once only. A draft card offers the extra buttons only for a plain ask, and otherwise is once only
with the reason. (Answer 1)
Proves: allow-for-this-run-works-on-your-own-draft; unit tests `draft_card_for_an_attached_policy_ask_is_once_only`, `this_run_press_leaves_the_draft_unchanged`, `draft_run_ignores_saved_choices` (narrowed to "Always" rows)
Status: met

**AA-R213** WHEN the words driving the owner's own draft run are not the owner's, or VAM cannot tell,
THE SYSTEM SHALL show once only cards with the AA1 reasons and not use a this-run choice, while rules
already written in the draft keep working. (Answer 1)
Proves: unit tests `paused_draft_card_is_once_only`, `paused_draft_ignores_a_this_run_choice`, `paused_draft_keeps_its_own_allow_rule`
Contract: existing approval fields `alwaysOffered`, `lockedReason`
Status: met

### The rule "ask every time"

**AA-R214** WHEN an author saves a tool rule with the decision `askEveryTime` for one tool, or for all
tools of a skill or connection, THE SYSTEM SHALL store it and give it back unchanged in the draft and
in the release, and refuse it anywhere else.
Proves: an-ask-every-time-tool-asks-for-each-call (draft and release); unit tests `ask_every_time_round_trips`, `ask_every_time_is_refused_as_a_default_and_on_a_website`
Contract: `{"target": "builtin:run", "decision": "askEveryTime"}` in `permissions.tools.rules`. 400 that
names the field on `tools.default`, on target `tools:*`, and on any `internet` rule
Status: met

**AA-R215** WHEN several rules match a tool THE SYSTEM SHALL pick the deciding rule as today, with
`askEveryTime` stricter than `ask` and weaker than `deny`: inside the agent the most specific rule
wins, and a deny from a skill, connection or organisation still wins over it.
Proves: unit tests `exact_rule_beats_a_skill_wide_ask_every_time`, `ask_every_time_beats_the_default`, `a_source_deny_beats_ask_every_time`, `cedar_sees_ask_for_ask_every_time`
Contract: the Cedar policy and its inputs do not change. It sees `ask`
Status: met

**AA-R216** WHEN an ask-every-time tool is called, in a draft or a released run, THE SYSTEM SHALL show
a once only card with the reason, and not use any saved choice, this-run choice or earlier "Allow
once". Saved choices stay listed. (Answer 5)
Proves: an-ask-every-time-tool-asks-for-each-call; unit tests `ask_every_time_reason_order`, `ask_every_time_ignores_choices`, `ask_every_time_ignores_an_earlier_session_grant`, `always_on_an_ask_every_time_draft_is_409`
Contract: `alwaysOffered` false, `lockedReason` = `the agent's rule: asks every time`. When another reason
also applies, one is shown, in this order: the AA1 "whose words" reason, then the reason of a safety
check, skill, connection or policy, then this one
Status: met

**AA-R217** WHEN a call of an ask-every-time tool is approved THE SYSTEM SHALL let exactly one call run,
with the arguments as approved or as changed on the card, so that the same call made again gets a new
card, also when both calls came in one turn.
Proves: an-ask-every-time-tool-asks-for-each-call; unit tests `ask_every_time_pass_is_used_by_one_call`, `two_identical_calls_get_two_cards`, `amended_call_uses_the_pass_once`
Status: met

**AA-R218** WHEN an approved call of an ask-every-time tool has not run yet THE SYSTEM SHALL keep its
approval through a pause or a restart; once the call has started, a failure or an interruption does not
give the approval back, and a denied call leaves none, so the next try asks.
Proves: an-ask-every-time-tool-asks-for-each-call (node restart while the card waits); unit tests `unused_pass_survives_a_new_session`, `failed_call_does_not_return_its_pass`, `denied_call_leaves_no_pass`
Contract: a call that VAM already recorded as sent is replayed from the record, as today, with no card
Status: met

**AA-R219** WHEN a tool that has its own confirmation or its own check of the agent's rule is marked
`askEveryTime` THE SYSTEM SHALL treat it as it treats `ask` today, so it is not lost and never asks
twice for one call.
Proves: unit tests `opt_in_tools_treat_ask_every_time_as_ask`, `ask_person_with_ask_every_time_asks_once_and_sends`, `background_start_with_ask_every_time_starts_once`, `reply_with_ask_every_time_sends_once`, `run_step_uses_an_ask_every_time_pass_once`
Contract: covers `ask_person`, the reply and decline tools, hand-offs, background starts, publishing a
page and `notifications_list` (not offered under `ask` today, and so not here). Page buttons ask every time
already and do not change
Status: met

**AA-R220** WHEN a person reads the effective permissions of an ask-every-time tool, or asks why it
asks, THE SYSTEM SHALL answer `ask` with the reason beside it, and keep the row open to edit.
(Answer 5)
Proves: an-ask-every-time-tool-asks-for-each-call; unit test `effective_and_explain_read_ask_with_the_reason`
Contract: `GET /v1/agents/{urn}/permissions/effective`: `decision: "ask"`, `locked: false`, `lockedReason` =
the text of AA-R216. `GET .../permissions/explain`: `decision: "ask"`, with the reason in `text`. No new field
Status: met

**AA-R221** WHEN a release changes a tool to or from `askEveryTime` THE SYSTEM SHALL suggest a minor
version, and call it stricter from allow, ask or by side effect, and looser towards them. A change to
deny stays major. (Answer 5)
Proves: unit tests `ask_to_ask_every_time_is_stricter_and_minor`, `ask_every_time_to_ask_is_looser_and_minor`, `ask_every_time_to_deny_is_major`
Contract: existing release suggestion fields. The sentence starts `Now asks every time:`
Status: met

### Record and docs

**AA-R222** WHEN "Allow for this run" is pressed or a this-run choice lets a call through THE SYSTEM
SHALL record the press, with its waiting call, as approved for this run by the person, and each later
call as decided by a saved choice, and keep both after the choice is deleted. (Answer 6)
Proves: allow-for-this-run-holds-until-the-run-ends (receipt after the run); unit test `this_run_receipt_survives_the_cleanup`
Contract: run receipt: `resolution` gains `approved-for-run`; later calls have `decidedBy: saved_choice`; the
button is stored in the existing column `approvals.remember`; no new field
Status: met

**AA-R223** WHEN AA2 is built THE SYSTEM SHALL describe both values, their limits and the three-button
meaning of `alwaysOffered` in the docs, `docs/api/openapi.yaml` and the TypeScript types.
Proves: Unproven: checked by reading `security/permissions.md`, `security/hitl-lifecycle.md`, `security/run-receipt.md`, `runtime/workflow.md`, `authoring/agent-spec.md` and `openapi.yaml`; `vam-e2e check` proves only the pages' scenario links
Status: met

## Scenarios (new)

- `allow-for-this-run-holds-until-the-run-ends`: on a released agent, press it on the first card; a
  different call of the same tool runs with no card, also after a steer message and a node restart in
  the same run; `savedChoices` is empty; the next message in that chat asks; the receipt says approved
  for this run, then saved choice.
- `a-this-run-choice-pauses-after-the-run-reads-flagged-text`: press it, the run reads flagged text, and
  the next call asks once only with the AA1 reason.
- `a-this-run-choice-does-not-reach-a-background-job`: press it in the chat; the job that this run starts
  asks on its own card.
- `allow-for-this-run-works-on-your-own-draft`: press it in a draft run; the next call has no card, the
  draft's permissions are unchanged, and the next run asks.
- `an-ask-every-time-tool-asks-for-each-call`: in a draft and then a release, the card is once only with
  the reason, and "Allow for this run" gets 409; the node restarts, "Allow once" runs the call, and the
  exact same call asks again; the effective permissions read `ask` with the reason.

Existing scenarios that change: none expected.

Existing scenarios that must stay green:

- AA1: `always-allow-on-a-released-agent-stops-the-asking`, `always-deny-on-a-released-agent-blocks-later-calls`, `a-saved-choice-is-listed-and-can-be-reset`, `a-saved-choice-is-only-the-owners`, `a-new-version-that-denies-the-tool-wins-over-a-saved-choice`, `a-saved-choice-pauses-after-the-chat-reads-flagged-text`, `a-shared-app-run-never-offers-always`, `a-background-job-uses-and-saves-the-main-workspaces-choices`, `always-allow-and-always-deny-are-remembered`
- Cards, restarts and steering: `approval-suspends-and-resumes`, `parked-approval-survives-a-restart`, `work-survives-vamd-restart-mid-task`, `decision-on-a-warm-session-resumes-once`, `steer-changes-the-running-task`, `receipt-shows-denial-before-approval`, `slack-decision-needs-the-handle-and-the-linked-account`
- Tools with their own confirmation: `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`, `a-colleague-answers-and-the-reply-comes-back-to-the-asker`, `a-colleague-declines-and-the-asker-is-told`, `a-delegated-agent-asks-the-member-in-its-own-thread`, `an-outside-action-the-policy-asks-about-waits-for-approval`, `booking-asks-with-the-skills-card-and-approve-books-it-unchanged`

Test tooling: no new runner step. The `approve` step knows only "Always", so the scenarios press "Allow
for this run" with `identity-request`. New world pieces: an agent
whose `write_file` is `askEveryTime`, and an agent with a second tool that asks, whose open card holds the
run while the scenario steers it and restarts the node.
Two open cards, a failing read or save, and hand-offs are unit tests, as in AA1.

Where the build starts (paths in `crates/vam-orchestrator/src/` unless given):

- Values: `proto/vam/v1/hitl.proto:59`, `proto/vam/v1/agentic_spec.proto:121`, `crates/vam-spec/src/permissions.rs:424-600`, `crates/vam-spec/src/encoding.rs:176-326`, `crates/vam-security/src/permissions.rs:195-225, 591-640`
- Press: `api/mod.rs:2038-2070`, `api/decide.rs:125-215`, `workflow.rs:1862-2001`; choices: `saved_choices.rs`, `choice_use.rs`
- End of a run: many paths set it, but the trigger `runs_ended_at` (`run_facts.rs:262-268`) fires on all of them
- Tools that test for exactly `ask` or `allow`: `ask_person.rs:113-127`, `request_reply.rs:83-119`, `delegation.rs:310-325`, `capability_map.rs:62-76`, `notifications_tool.rs:21-33`
- Take care: `security.rs:2979, 3074, 3159` look only for a session grant. If these tools got a one-call pass, it would be used up before that check and the card would come back for ever
- Release words: `catalog_suggest.rs:385-425`; without a change they would say "Now decided by side effect"

## Release notes

- New answer on an approval card: "Allow for this run". On a card that offers it, the tool
  stops asking until the run ends, on released agents and on your own drafts. VAM still asks for its own
  safety checks, for a skill, connection or policy that demands it, and when the words may not be yours. The button in the app comes with AA3; the API works
  at once.
- Authors can set a tool to `askEveryTime`. Each new call then gets a card, unless
  something denies it, and each "Allow once" is used up by one call.
- In your own draft, "Always" is not offered while the words in the chat may not be yours, or when
  something other than the agent's own rule asks.
- Update every node before you publish an agent that uses `askEveryTime`.

Known limits:

- A node that is not updated refuses every tool of an agent that uses `askEveryTime`, and an older `vam`
  command line gives an error on it. Nothing runs without a card because of this.
- "Allow for this run" on `run` covers every command until the run ends.
- It is not in the list of saved choices. To end it sooner, stop the run. On a released agent,
  resetting a saved choice for the same tool ends it too.
- A hand-off, a background job and each scheduled run ask for themselves.
- On tools that are only `ask`, the exact same call can still run again in that run after "Allow once",
  as today.
- If an approved call fails, trying it again needs a new answer.
- A saved "Always deny" does not refuse an ask-every-time tool: no saved choice answers it (AA-R216), so it shows a card.
- A fixed playbook step (`run_step`) cannot run a tool that asks every time: the step ends with an error and no card.
  A tool that is only `ask` has the same limit today, unless that exact call was allowed once before in the session.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AA-R7, AA1 answer 1 | B | Roshan, 2026-12-24 18:57Z | | on the owner's own draft, "Always" is not offered in a paused chat or when the ask is not a plain ask |
| 2026-12-24 | AA1 definition of "saved choice" | A | Roshan, 2026-12-24 18:57Z | | means an "Always" row only; a this-run row has its own name |
| 2026-12-24 | AA-R205 | A | Roshan, 2026-12-24 19:13Z | | one new internal trigger deletes a run's choices when it ends; `runs_ended_at` alone misses a run whose `ended_at` is already set. No new table or column |
| 2026-12-24 | AA-R200, AA-R208 | A | Roshan, 2026-12-24 19:13Z | | after "Always deny", the waiting call gets a pass for that one call, only while the deny stands and the chat is not paused at the press |
| 2026-12-24 | AA-R203, AA-R209, AA-R212 | A | Roshan, 2026-12-24 19:13Z | | paused between card and press: on the owner's draft the waiting call runs once; on a released agent VAM asks once more |
| 2026-12-24 | AA-R219 | A | Roshan, 2026-12-24 19:13Z | | `run_step` with filled-in arguments keeps its two cards, one for the rule and one for the arguments |
| 2026-12-24 | AA-R216 | A | Roshan, 2026-12-24 19:13Z | | the order of reasons applies to ask-every-time tools only |
| 2026-12-24 | AA-R200, AA-R209 | A | Roshan, 2026-12-24 19:13Z | | "Allow once" on another card while a this-run choice stands is a pass for that one call |
| 2026-12-24 | AA-R212, AA-R213 | A | Roshan, 2026-12-24 19:13Z | | a draft run in a place that can't hold a choice (for example a workspace with no agent, or no chat of its own) is once only, with "could not check" |
