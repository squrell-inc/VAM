---
feature: Always allow
code: AA
lane: always-allow (branch feat/always-allow)
phase: AA1
title: Saved choices on released agents
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan, 2026-12-24, with all recommended answers
design: design/always-allow.md (sections 2, 5 to 10, "The one firm rule" in section 3, phase line AA1 in section 11)
depends_on: none
tracker: .cursor/workstreams/always-allow.md (made at /build)
new_routes:
  - DELETE /v1/agents/{urn}/permissions/choices/{choice_id} (design section 6, approved by Roshan 2026-12-24)
changed_routes:
  - GET /v1/agents/{urn}/permissions/effective gains `savedChoices` (design section 6, approved by Roshan 2026-12-24)
  - POST /v1/approvals/{id}/decide takes the existing `remember` values on released runs; no new field or value
locked_decisions_relied_on:
  - Approved deviation (Roshan 2026-12-24) from design/agent-experience.md decision 7 and IV.7, "released approvals are once only": a choice is now saved for that workspace and that agent
  - Design decision 1 (Roshan 2026-12-24): VAM's own card stays for words that are not yours, for the rest of that chat
  - Design decision 4 (Roshan 2026-12-24): a background job shares the choices of the main workspace
  - Design decision 5 (Roshan 2026-12-24): a reset counts at once, even in a run that is going
---

# AA1: Saved choices on released agents

Notes: read against VAM `feat/always-allow` at `7a3adb8` (code same as main `51058d0`).

## Intent

On a released agent, one press of "Always allow" or "Always deny" lasts for that workspace, until the
owner resets it. A saved choice only answers a plain ask. It never skips VAM's own safety checks, and
it does not count when the words driving the run are not the owner's.

## Out of scope

- `REMEMBER_THIS_RUN`, `askEveryTime`, and using up "Allow once" after one call (AA2).
- All app work (AA3). New `vam.question` fields, `instructions` and Skip (AA4).
- Telling the agent what was allowed (AA5). Other card layouts (AA6).
- Organisation rules, the `vam` CLI and Slack.
- `tool_choices.run_id` is made in AA1, with the rest of the approved table, so AA2 needs no table
  change. In AA1 it is always empty, and a row that has one is ignored.

## Answered by the owner

Roshan approved all six recommended answers on 2026-12-24.

1. **Do saved choices and the firm rule apply to draft runs?** Design section 2 says "Always" on your
   own draft works as today. Section 7 says cards offer only "Allow once" and "Deny" when the words
   are not yours, with no exception for drafts. Answer: draft runs stay exactly as today, and
   saved choices count only in released runs. Affects AA-R7.
2. **Do saved choices count when a pinned card refreshes itself?** The design does not name these
   runs, and nobody typed anything to start them. Answer: no, they behave as today. Affects
   AA-R13.
3. **You press "Always deny" on one card, then "Allow once" on another card that was already open.
   What happens?** The design says each card needs its own answer, and that "Always deny" wins over
   an *earlier* "Allow once". Answer: the newest answer wins for that one waiting call, and the
   saved deny holds for every later call. Affects AA-R15.
4. **What exact words say why "Always" is missing?** The design only says the card says why.
   Answer, one line for each cause, affects AA-R16 to AA-R20:
   - shared App: `shared App: asks every time`
   - outside trigger: `started by an outside trigger: asks every time`
   - colleague: `a colleague's words are in this chat: asks every time`
   - suspicious text: `suspicious text in this chat: asks every time, a new chat starts clean`
   - VAM cannot tell: `could not check whose words are in this chat: asks every time`
5. **Where does the record show a saved choice?** The design asks for the words but approves no new
   field. Answer: new values in fields the receipt already has, and no new field on the
   approvals API. A press reads `resolution: approved-always` or `rejected-always`. A call that a
   choice decided gets its own receipt line with `decidedBy: saved_choice`. Affects AA-R24.
6. **A chat with somebody else's words in it creates a schedule. Do saved choices count in the
   schedule's runs?** The design says your own schedules count as yours, and does not cover this case.
   Those runs start in a new chat, so the firm rule could be avoided this way. Answer: no, runs
   of a schedule or delayed message made in a paused chat are paused too. Affects AA-R20.

## Requirements

"The owner" is the owner of the workspace. A "plain ask" is an ask that comes only from the agent's
own rule or its default. A "saved choice" is one row in `tool_choices` with an empty `run_id`. "Not the owner's words" means
any cause in AA-R17 to AA-R20. "Paused" means that saved choices do not count. "Once only" means the card has `alwaysOffered` false and offers only
"Allow once" and "Deny".

### Saving a choice

**AA-R1** WHEN the owner presses "Always allow" on a released run's card that offers it THE SYSTEM
SHALL save "allow" for that workspace and tool, and let the waiting call run, without giving that
exact call any pass that would outlive a reset or a pause of the choice.
Proves: always-allow-on-a-released-agent-stops-the-asking; unit test `always_press_grants_only_the_waiting_call`
Contract: `POST /v1/approvals/{id}/decide` with the existing "Always allow" value of `remember`; answer as today
Status: met

**AA-R2** WHEN the owner presses "Always deny" on a released run's card that offers it THE SYSTEM
SHALL save "deny" for that workspace and tool, and refuse the waiting call.
Proves: always-deny-on-a-released-agent-blocks-later-calls
Contract: `POST /v1/approvals/{id}/decide` with the existing "Always deny" value of `remember`; answer as today
Status: met

**AA-R3** WHEN an "Always" press is handled THE SYSTEM SHALL store the choice, the decision and the
button pressed in one step, so that a press that fails, or loses to another decision on the same
card, saves nothing.
Proves: unit tests `losing_always_press_saves_nothing`, `failed_decision_leaves_no_choice_and_an_open_card`
Contract: the losing press gets 409 "already decided", as today. Stored in table `tool_choices` with the
fields of design section 5, one row per workspace, run (empty here) and tool, and in the new column
`approvals.remember`
Status: met

**AA-R4** WHEN the owner presses "Always" again for a workspace and tool that already have a choice
THE SYSTEM SHALL keep one choice, which stays the same if the press agrees with it and is replaced if
it does not.
Proves: unit tests `same_always_press_changes_nothing`, `opposite_always_press_replaces_the_choice`
Status: met

**AA-R5** WHEN an "Always" press on a released run comes from anyone but the owner THE SYSTEM SHALL
refuse it as today and save nothing, while the owner needs only the right to answer cards and no
right to edit the agent.
Proves: a-saved-choice-is-only-the-owners; unit tests `admin_cannot_save_for_the_owner`, `slack_press_cannot_save`
Contract: another person, an admin included, 404; an App key 403; Slack stays once only
Status: met

**AA-R6** WHEN "Always" is pressed on a card that does not offer it THE SYSTEM SHALL answer 409 with
the card's `lockedReason`, save nothing, and leave the card open.
Proves: a-saved-choice-pauses-after-the-chat-reads-flagged-text (refused, card still open); unit test `always_not_offered_is_409_with_the_reason`
Contract: `POST /v1/approvals/{id}/decide` 409
Status: met

**AA-R7** WHEN a draft run calls a tool or "Always" is pressed on its card THE SYSTEM SHALL behave as
today: the owner's "Always" is written into the draft, someone else's draft run is once only, and
saved choices are neither read nor written. AA2 narrows this for the owner's own draft (AA-R212,
AA-R213). (Answer 1)
Proves: always-allow-and-always-deny-are-remembered; unit test `draft_run_ignores_saved_choices`
Status: met

### When "Always" is offered

**AA-R8** WHEN a released run of an agent with `permissions` shows a card for a plain ask, and the
words driving the run are the owner's, THE SYSTEM SHALL send `alwaysOffered` true and no
`lockedReason`.
Proves: always-allow-on-a-released-agent-stops-the-asking; member-chats-with-a-released-agent
Contract: existing approval fields `alwaysOffered`, `lockedReason`
Status: met

**AA-R9** WHEN the ask does not come from a plain ask THE SYSTEM SHALL ignore saved choices for that
call and show a once only card that says why, which covers agents on the old policy format, a demand
from a skill, a connection or an attached policy, VAM's own safety checks, page buttons, asking a
colleague, and starting a background job.
Proves: booking-asks-with-the-skills-card-and-approve-books-it-unchanged; an-outside-action-the-policy-asks-about-waits-for-approval; the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread; unit tests `legacy_policy_is_once_only`, `attached_policy_ask_beats_a_saved_allow`, `page_button_ignores_saved_choices`, `a_skills_demand_ignores_a_saved_allow`, `a_connections_demand_is_once_only`, `a_background_start_is_once_only`
Contract: existing approval fields `alwaysOffered`, `lockedReason`
Status: met

### Using a choice

**AA-R10** WHEN a call meets a plain ask and the choice is "allow" THE SYSTEM SHALL let it through
with no card, and still apply every safety check VAM has today.
Proves: always-allow-on-a-released-agent-stops-the-asking (a later run, and after a node restart); unit test `saved_allow_still_meets_the_safety_checks`
Status: met

**AA-R11** WHEN a call meets a plain ask and the choice is "deny" THE SYSTEM SHALL refuse it with no
card, even if the exact same call was allowed once before, except for the one waiting call of AA-R15,
and tell the agent: "The person chose Always
deny for this tool in this workspace. They can reset it in the agent's Permissions."
Proves: always-deny-on-a-released-agent-blocks-later-calls; unit test `saved_deny_beats_an_earlier_allow_once`
Status: met

**AA-R12** WHEN the agent version of the run allows or denies the tool by its own rule THE SYSTEM
SHALL follow that rule and not the saved choice.
Proves: a-new-version-that-denies-the-tool-wins-over-a-saved-choice; unit test `agent_allow_rule_ignores_a_saved_deny`
Status: met

**AA-R13** WHEN a released run is started by the owner, by the owner's own schedule (run source
exactly `broker:vam.schedule`), or as a hand-off
from such a run THE SYSTEM SHALL use the choices of the workspace the run works in, so a hand-off to
another agent never uses the choices of the workspace that handed it over. (Answer 2)
Proves: a-schedule-uses-the-choices-of-its-workspace; unit tests `hand_off_uses_its_own_workspaces_choices`, `card_refresh_ignores_saved_choices`
Status: met

**AA-R14** WHEN a background job works in a hidden copy of a workspace THE SYSTEM SHALL read choices
from the main workspace and save them there, and never use the copy's own id: if it cannot tell which
workspace is the main one, it asks with a once only card.
Proves: a-background-job-uses-and-saves-the-main-workspaces-choices; unit test `unknown_main_workspace_asks`
Status: met

**AA-R15** WHEN "Always" is pressed on one card while other cards for the same tool are open THE
SYSTEM SHALL leave the other cards open, and let the owner's own answer on each decide its waiting
call and no other call. (Answer 3)
Proves: unit tests `other_open_card_still_needs_its_answer`, `allow_once_on_an_open_card_after_always_deny_runs_once`
Status: met

**AA-R16** WHEN VAM cannot read the saved choices, or cannot tell whose words drive the run, THE
SYSTEM SHALL ask, with a once only card in the second case, which covers a source, App, thread or
earlier run it cannot read, a run source it does not know, a call with no known run, and a suspicious
text mark that is not saved yet.
(Answer 4)
Proves: unit tests `unreadable_choices_ask`, `unreadable_source_asks`, `unknown_source_asks`, `call_without_a_run_asks`, `unsaved_mark_asks` (the save fails, the next call asks, and the mark is tried again)
Status: met

### The firm rule

While any of these holds, saved "allow" and saved "deny" both pause: the call gets a once only card.
A paused choice stays saved.

**AA-R17** WHEN the run is in a shared App, was started by an outside trigger (any `broker:` source except `broker:vam.schedule`), or was started by a
colleague's request or reply, or its thread was opened by a colleague's request, THE SYSTEM SHALL
pause saved choices for the run and say so in `lockedReason`. (Answer 4)
Proves: a-shared-app-run-never-offers-always; an-outside-trigger-asks-despite-a-saved-choice; a-colleagues-request-asks-despite-a-saved-choice; unit test `each_outside_source_pauses_choices`
Contract: existing approval fields `alwaysOffered`, `lockedReason`
Status: met

**AA-R18** WHEN VAM's scan marks a run for suspicious text THE SYSTEM SHALL pause saved choices from
the next tool call of that run, even for a call that a choice let through earlier in the run. The
scan also reads what a skill's own web calls (`http_get`, `http_write`) return, only to decide on the
pause: the agent gets that text unchanged. (Answer 4)
Proves: a-saved-choice-pauses-after-the-chat-reads-flagged-text; unit tests `saved_deny_pauses_too`, `flagged_skill_web_text_pauses_choices`
Contract: existing approval fields `alwaysOffered`, `lockedReason`
Status: met

**AA-R19** WHEN a run in a chat was paused for any cause in AA-R16 (whose words), AA-R17, AA-R18 or
AA-R20 THE SYSTEM SHALL keep saved choices paused for every later run in that chat, also after the
chat is shortened or the node restarts, while a new chat in the same workspace starts clean.
(Answer 4)
Proves: a-saved-choice-pauses-after-the-chat-reads-flagged-text (next message, then a new chat); unit tests `pause_survives_a_shortened_chat`, `pause_survives_a_restart`
Status: met

**AA-R20** WHEN a paused run hands work to another agent, starts a background job, sends a report, or
creates a schedule or delayed message THE SYSTEM SHALL pause saved choices in every run that this
starts too, and in every run further along. (Answers 4 and 6)
Proves: unit tests `hand_off_from_a_paused_run_is_paused`, `background_job_from_a_paused_run_is_paused`, `report_from_a_paused_run_pauses_the_reader`, `schedule_from_a_paused_run_is_paused`
Status: met

### List and reset

**AA-R21** WHEN a person reads an agent's effective permissions THE SYSTEM SHALL list in
`savedChoices` all of that person's own choices for that agent, and nobody else's, with the
workspace's current name, also when the version shown has no such tool or uses the old policy format.
Proves: a-saved-choice-is-listed-and-can-be-reset; a-saved-choice-is-only-the-owners; unit test `choice_for_a_missing_tool_is_still_listed`
Contract: `GET /v1/agents/{urn}/permissions/effective`: `savedChoices: [{choiceId, spaceId, spaceLabel, target, decision: "allow" | "deny", createdAt}]`, `[]` when none; `createdAt` is a date-time string
Status: met

**AA-R22** WHEN a reset names a choice THE SYSTEM SHALL remove it and write who reset which choice,
and when, to the audit log if it is the caller's own choice for that agent, and otherwise answer 404
and change nothing.
Proves: a-saved-choice-is-listed-and-can-be-reset; a-saved-choice-is-only-the-owners; unit test `reset_is_in_the_audit_log`
Contract: `DELETE /v1/agents/{urn}/permissions/choices/{choice_id}`, no body, needs `approvals:write` as answering a card does: 204; 404 when unknown, already reset, another agent's or not the caller's (an admin included); 403 without the right (an App key)
Status: met

**AA-R23** WHEN a choice is reset THE SYSTEM SHALL ask again from the next tool call in every run of
that workspace, runs already going and their background jobs included, even for the exact call on
which "Always allow" was pressed.
Proves: a-saved-choice-is-listed-and-can-be-reset; unit test `reset_counts_in_a_run_that_is_going`
Status: met

**AA-R27** WHEN an agent's run, an App key or a trigger's credential tries to save or reset a choice
THE SYSTEM SHALL refuse and change nothing, and give agents no tool that can do either.
Proves: a-saved-choice-is-only-the-owners (App key); unit tests `no_agent_tool_saves_or_resets_a_choice`, `trigger_credential_cannot_save_or_reset`
Status: met

**AA-R28** WHEN a released run's card was opened before the node was updated to AA1 THE SYSTEM SHALL
keep it once only until it is answered.
Proves: unit test `card_from_before_the_update_stays_once_only`
Status: met

### Record, erase and docs

**AA-R24** WHEN "Always" is pressed or a saved choice decides a call THE SYSTEM SHALL record the
press, with the call that was waiting on it, as approved always or denied always by the person, and
each later call as decided by a saved choice and never as approved by the person. (Answer 5)
Proves: always-allow-on-a-released-agent-stops-the-asking (receipts of both runs); always-deny-on-a-released-agent-blocks-later-calls; unit test `saved_choice_call_is_not_shown_as_approved`
Contract: `GET` run receipt: `resolution` gains `approved-always` and `rejected-always`; each call that a choice allowed or denied is its own line with `decidedBy: saved_choice`; no new field
Status: met

**AA-R25** WHEN a workspace is erased THE SYSTEM SHALL delete its saved choices with it.
Proves: unit test `erasing_a_space_deletes_its_choices` (no route erases a personal workspace today, and shared App workspaces never hold choices, so no scenario can show it)
Status: met

**AA-R26** WHEN AA1 is built THE SYSTEM SHALL describe saved choices, the firm rule, the list and the
reset in the docs and `docs/api/openapi.yaml`, with no page left that says released agents are once
only.
Proves: Unproven: checked by reading `security/permissions.md`, `runtime/workflow.md`, `orchestrator/catalog.md`, `orchestrator/member-agents.md` and `openapi.yaml`; `vam-e2e check` proves only the pages' scenario links
Status: met

## Scenarios (new)

- `always-allow-on-a-released-agent-stops-the-asking`: Always allow on a card, then a second chat and a chat after a node restart run the tool with no card; the first receipt says approved always, the second says saved choice.
- `always-deny-on-a-released-agent-blocks-later-calls`: Always deny on a card, then a second chat is refused with no card and the agent gets the new text.
- `a-saved-choice-is-listed-and-can-be-reset`: the list is empty, then shows the choice with the workspace's name (a member reads it with `?version=`, as today); reset gives 204, again gives 404, and the next call asks.
- `a-saved-choice-is-only-the-owners`: a member saves a choice; the admin and another member do not see it and get 404 on reset; an App key gets 403.
- `a-new-version-that-denies-the-tool-wins-over-a-saved-choice`: after a release that denies the tool, the call is refused by the agent's rule and the choice is still listed.
- `a-saved-choice-pauses-after-the-chat-reads-flagged-text`: with a saved allow, the run reads flagged text and the next call asks once only; Always is refused; the next message in that chat asks too; a new chat does not.
- `an-outside-trigger-asks-despite-a-saved-choice`: the owner always allows a tool, and their own chat runs it with no card; then a trigger's run in the same workspace asks once only with the trigger reason.
- `a-colleagues-request-asks-despite-a-saved-choice`: the same check first; then a run in a thread that a colleague opened in that workspace asks once only with the colleague reason.
- `a-shared-app-run-never-offers-always`: a guarded tool in a shared App asks once only with the shared App reason.
- `a-schedule-uses-the-choices-of-its-workspace`: a scheduled run uses the saved allow with no card.
- `a-background-job-uses-and-saves-the-main-workspaces-choices`: Always allow on a job's card is listed under the main workspace, and the next job does not ask.

Existing scenarios that change, because they say "once only" today:

- `always-allow-and-always-deny-are-remembered`: only its last step. The released run still asks, now with `alwaysOffered: true`. The draft steps stay as they are.
- `member-chats-with-a-released-agent`: its first card has `alwaysOffered: true`. The rest stays.
- `released-agent-approvals-are-once-only`: retired. The first two new scenarios replace it. Its name goes from `e2e/docs-features.yaml` and the pages that list it, and row A.9 of `design/scenarios.md` is corrected.

Existing scenarios that must stay green:

- Cards and approvals: `approval-suspends-and-resumes`, `parked-approval-survives-a-restart`, `receipt-shows-denial-before-approval`, `slack-decision-needs-the-handle-and-the-linked-account`, `an-app-approval-reaches-the-app-owner`
- Safety checks and skills: `remember-asks-after-the-run-reads-flagged-text`, `booking-asks-with-the-skills-card-and-approve-books-it-unchanged`, `an-outside-action-the-policy-asks-about-waits-for-approval`
- Colleagues: `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`, `a-colleague-answers-and-the-reply-comes-back-to-the-asker`, `a-colleague-declines-and-the-asker-is-told`
- Other runs: `a-background-job-comes-back-for-review-and-applies`, `a-background-start-that-is-denied-or-over-the-limit-starts-nothing`, `a-delegated-agent-asks-the-member-in-its-own-thread`, `a-scheduled-assistant-hands-work-off-and-reports-back`, `refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version`, `erasing-a-space-scrubs-what-its-runs-held`

Test tooling: the runner needs no new step. The scenarios use `identity-request`, because `api-call`
cannot keep the choice id or expect a 404. New world pieces: an agent that may read flagged text
(`echo_read_page`) and must ask for `write_file`; a schedule agent, a trigger agent and a colleague's
agent that each must ask for `write_file`. The runner cannot check the text of a refused press,
cannot decide a card twice, cannot handle two open cards well, and cannot make a read or a save fail,
so those cases are unit tests.

## Release notes

- On released agents, "Always allow" and "Always deny" now work. The choice holds for that agent in
  that workspace until you reset it.
- When the words in a chat may not be yours, VAM asks each time and says why. A new chat starts clean.
- An agent's effective permissions list your saved choices, and you can reset each one.
- Cards that are open during the update stay once only. The app's own changes come in AA3. The API and
  the existing `vam approve decide --always` work at once.

Known limits:

- "Always allow" on `run` covers every command.
- The suspicious text scan covers the web and connected apps through VAM's tools. It does not cover
  what a command prints or what is in a file.
- Words from a colleague, or suspicious text, that the agent saved to memory can come up later in a
  clean chat, and do not pause it.
- For chats that were already shortened before the update, VAM knows only about the runs it can still
  see.
- While a chat is paused, a saved "Always deny" gives a card too, and not a silent refusal.
- After a plain "Allow once", the exact same call can run again in that run, as today (AA2).
- A saved "Always deny" answers only an ask. If a new version allows the tool, that rule wins.
- On a playbook that itself asks before it starts, "Always allow" on the tool still leaves the playbook's own card.
- A choice for a connected app's tool covers every connection to that server.
- A run that was already going when the node was updated pauses choices in its chat for good, as AA-R19
  says. A new chat starts clean.
- If a tool's connection needs a sign-in, that card comes first, also over a saved "Always deny". The
  refusal follows after the sign-in.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AA-R18 | B | Roshan, 2026-12-24 07:12Z | wave 2 | a skill's own web calls are scanned too, only for the pause; memory added to the known limits |
| 2026-12-24 | AA-R7, answer 1 | B | Roshan, 2026-12-24 18:57Z | AA2 spec | takes effect when AA2 is built: a draft card offers "Always" only for a plain ask in a chat that is not paused |
