---
feature: chores
code: CH (CH4 uses CH-R400 to CH-R499)
lane: feat/chores
phase: CH4 (size S to M)
title: A website or a tool for your agents
status: verified
approved_by: the coordinator, under Roshan's overnight instruction of 2026-12-26 19:16Z and 19:20Z, with a rule that someone wrote never undone from the chat (CH-R412), a general "asks first" that a card may turn off (CH-R420), and agents named by name among the person's own (CH-R401). Roshan has not read it yet.
approved_at: 2026-12-26T23:09:33Z
open_for_roshan:
  - may the receipt's `changes` name the agent that changed ("Open for Roshan")
owner_page: https://claude.ai/artifact/TUdmZE1Fa2iLK3KtFeUcAy
design: design/chores.md (approved by Roshan, 2026-12-26), sections 2 to 7 and 9; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
depends_on:
  - spec/features/chores/2-secrets-and-accounts.md (CH1, VAM), read with its code on claude/project-thread-l1pl6x (4bd7471f)
  - spec/features/chores/3-the-chores-card.md (CH2, Squrell-App), read here as if built
amends:
  - CH-R102. The rule also opens ALLOW_TOOL and ALLOW_HOST when the call names an agent (CH-R400)
  - CH-R215 and CH-R216, and "form none" in CH2's table. What they say about an admin is only for a secret (CH-R440)
tracker: .cursor/workstreams/chores.md
repos:
  - VAM           # vam-spec, vam-runtime, vam-orchestrator, vam-cli, e2e/, docs/
  - Squrell-App   # the chores card, the address of an agent's page
new_routes: []
changed_routes: []   # POST /v1/approvals/{id}/decide gets more reasons for CH1's 409, no new shape
new_inputs:
  - agent, on propose_change for ALLOW_HOST and ALLOW_TOOL (design section 4)
locked_decisions_relied_on:
  - The person's assistant may propose a website or a tool for another agent of theirs, and the person confirms (design section 9, question 2).
  - The assistant's published rules must name the tool, and it must be the person's chosen assistant (question 3).
  - Confirming never gives the person a right they lack (design section 5).
  - VAM writes the card. Only the reason is the assistant's, and it is labelled so (design section 5).
  - It works after the agent is released, and the card says so and links to it (design section 2).
  - "Always allow" is never offered, and a proposal is not decided from a notification (CH-R124).
---

# CH4: A website or a tool for your agents

Nothing was run. Paths are in `crates/vam-orchestrator/src/` unless they say otherwise.

| Word | Meaning |
|---|---|
| Assistant | The agent that asks: the person's chosen assistant, in a run that may do chores (CH-R100) |
| Agent | The other agent, whose rules would change |
| Own agent | An agent whose draft belongs to the person (`load_agent_draft` without other people's drafts) |
| General rule | What decides when no narrower rule matches: the agent's default, `tools:*` or `internet:*` |
| Allow chore | A `propose_change` with `agent` |

## Intent

You ask your assistant to let one of your agents reach a website or use a tool. You confirm on a card, and VAM writes one rule in that
agent's draft. It works after the agent is released.

## Out of scope

- Releasing the agent, or offering to. The assistant can't do it, and the card only links to the agent.
- Rules of the assistant itself, of an agent from the marketplace, and of an agent that someone else owns.
- Removing or tightening a rule, patterns (`*.bank.com`, all tools of a skill), and web access as a whole. These stay in the agent's settings.
- VAM's own tools that a rule switches on, such as handing over work, asking a colleague, making pages or chores. They are not in the list that CH-R411 reads.
- Adding a skill or a connection to an agent.
- The assistant's prompt (CH3). It must say that `agent` exists.

## The settled shapes

**The call.** `agent` is the only new input. It is the agent's id, or its name as the person knows it.

```json
{ "change": "ALLOW_HOST", "agent": "Invoices", "target": "api.bank.com", "reason": "It reads your statements there" }
```

**The row.** No new column. `agent_urn` is the agent that changes, `proposed_by` the assistant, `target` the website or the tool's full
name (`builtin:run`, `skill:invoices/send`, `mcp:mcp.linear.app/create_issue`). `website`, `for_whom` and `auth` stay empty.

**The card.** No new field. `form` is `none`, `agentName` is the assistant, and `wordsNote` is as in CH-R111. VAM writes:

| Field | A website | A tool |
|---|---|---|
| `title` | Allow your agent Invoices to reach api.bank.com | Allow your agent Invoices to use the tool create_issue |
| `target` | `api.bank.com` | The tool's full name |
| `risk` | `high` | `medium` |
| `effect` | "In its draft it can't reach this website. After this it can, in every chat and schedule and for everyone who uses the agent, also with keys that are saved for this website. It works after the agent is released." | "In its draft it may not use this tool" or "In its draft it asks first", then "After this it uses it without asking" or "After this it asks first", then "in every chat and schedule and for everyone who uses the agent. It works after the agent is released." |

**The answer to the assistant** is today's (`outcome`, `change`, `target`, `note`). For `applied` the note names the agent, and says that the
rule is in its draft, that nothing works before a release, that only a person can release, and that the task goes on without it.

**What the assistant is told when VAM says no.** Nothing is stored, and no card is made.

| Case | Answer, after `propose_change: ` |
|---|---|
| No such agent, or one the person can't see | "Agent not found." |
| The id of an agent that the person can see but doesn't own, also one from the marketplace | "The person can't change this agent. Ask its owner, or look at its page." |
| Two or more own agents have this name | "More than one agent has this name. Give the id:", and at most five ids of the person's own agents |
| The assistant itself | "You can't change your own rules. For a website, ask without `agent`: it is then for this task only." |
| `ALLOW_TOOL` without `agent`, with only the rule | "Say which of the person's agents, in `agent`." |
| `agent` with another change | "agent is only for ALLOW_HOST and ALLOW_TOOL." |
| The agent has the older kind of rules | "This agent has the older kind of rules. The person must convert them on its page first." |
| Not one exact public website | "Give one website, like api.bank.com." |
| The agent has no such tool | "This agent has no such tool.", and the names of CH-R411 |
| The draft allows it already | "Nothing to ask. The agent's draft allows this already. If it doesn't work yet, the agent must be released." |
| A narrower rule decides, or the change would have no effect | "Another rule decides this. The person can look at it on the agent's page." |

## Requirements

Unit tests are in `vam-orchestrator` unless marked **run** (`vam-runtime`) or **app** (Vitest in Squrell-App).

### Who may ask, and for which agent

**CH-R400** WHEN a run may do chores (CH-R100, CH-R101) THE SYSTEM SHALL offer the input `agent`, and accept `ALLOW_HOST` and `ALLOW_TOOL` with it, with or without the switch. `ALLOW_HOST` without `agent` SHALL stay as in CH-R102. In every other run `agent` SHALL be refused with "Only the person's own assistant can ask for this.", and everything else SHALL be as before.
Proves: `an-assistant-changes-only-the-persons-own-agents`; units `an_agent_opens_two_more_changes`, `an_agent_outside_chores_is_refused`; unit (run) `the_agent_input_is_offered_only_for_chores`. Status: met

**CH-R401** WHEN `agent` is given THE SYSTEM SHALL first look whether it is the id or the name of the assistant itself (CH-R402), and then find it among the person's own agents: as an exact id, else as a name, in any letter case and without spaces around it. The name of an agent that isn't the person's own SHALL get "Agent not found", also when the person can see that agent. The other cases SHALL get their text in the table, and an agent that the person can't see SHALL get the same answer as one that doesn't exist.
Proves: `an-assistant-changes-only-the-persons-own-agents`; units `an_agent_is_found_by_id_or_name`, `a_hidden_agent_is_like_a_missing_one`. Status: met

**CH-R402** WHEN `agent` is the id of the assistant that asks, or its name and no own agent has the same one, THE SYSTEM SHALL refuse with its text in the table, also when the person owns the assistant.
Proves: `an-assistant-changes-only-the-persons-own-agents`; unit `an_assistant_never_changes_itself`. Status: met

### Checking a proposal

**CH-R410** WHEN a website is proposed for an agent THE SYSTEM SHALL take exactly one, with the check of CH-R103. No skill needs to declare it.
Proves: unit `an_agents_website_is_one_exact_public_name`. Status: met

**CH-R411** WHEN a tool is proposed THE SYSTEM SHALL accept exactly one tool from the list that the person sees on that agent's page (`permissions_view::effective_permissions` of the draft, without other people's drafts), by its short or full name. For any other name it SHALL answer with at most ten names from that list that share a word of three or more letters with the asked name, or, if none does, tell the assistant to ask the person for the name on the agent's page.
Proves: `an-assistant-changes-only-the-persons-own-agents`; units `only_a_listed_tool_can_be_allowed` (also that VAM's own switches and patterns are not accepted), `a_wrong_tool_name_gets_close_ones`. Status: met

**CH-R412** WHEN the target is known THE SYSTEM SHALL compare what the draft decides now with what it would decide with the new rule. It SHALL go on only if the decision becomes less strict and the general rule decides it now. A narrower rule in the draft that refuses or asks, such as `*.bank.com` or `skill:invoices/*`, SHALL never be replaced or overruled, and a rule outside the draft that still decides makes the change useless. Both get "Another rule decides this".
Proves: `a-rule-the-person-wrote-is-not-undone-from-the-chat`; units `only_the_general_rule_can_be_overruled` (default, `tools:*`, `internet:*`, exact, wildcard, refuse, ask, ask every time), `a_change_without_effect_is_refused`. Status: met

**CH-R413** WHEN an allow chore passes its checks THE SYSTEM SHALL apply CH-R108, together with the other chores of the run. The 24 hours after a refusal and "already waiting for a person" SHALL count for this agent and target, so that a refusal for one agent doesn't block another. It SHALL not count as one of the day's website requests to admins (`check_host_ask_cap`).
Proves: units `an_allow_chore_shares_the_run_limit`, `a_refusal_counts_for_one_agent`. Status: met

### The card

**CH-R420** WHEN an allow chore is stored THE SYSTEM SHALL write the card and the row as in "The settled shapes", with the before and after of CH-R412. The agent's name SHALL be plain text on one line, of at most 80 characters. If the name is empty, or another own agent has the same one, the title SHALL also have the last part of the id. `wordsNote` SHALL be as in CH-R111, because someone else's text may be why the assistant asks. A website's card SHALL say that saved keys for that website can be used too, because CH-R140 gives them to every session that may reach it. In the built-in card's description, the optional fields are no longer only for a secret or an account.
Proves: `a-website-allowed-for-an-agent-works-after-its-release`; units `an_allow_card_says_before_and_after` (also saved keys and `wordsNote`), `two_agents_with_one_name_are_told_apart`, `todays_cards_keep_their_bytes` (existing). Status: met

**CH-R421** WHEN an allow chore is listed in `GET /v1/change-requests?scope=mine` or by the CLI THE SYSTEM SHALL show it as a rule for that agent, named by the last part of its id, and never as an account. It SHALL never be in the list of an admin or of another person.
Proves: unit `an_allow_row_names_its_agent`. Status: met

### Confirming

**CH-R430** WHEN the person confirms THE SYSTEM SHALL, before anything is recorded and beside CH-R121, check again: the agent is still their own, their sign-in may write drafts (`can_write_drafts`), and CH-R410 to R412 still give the same card. If not, it SHALL answer 409 with the text below, record no decision, change nothing and leave the card open. If the draft allows it by now, the yes counts, and nothing is written.
Proves: `a-rule-the-person-wrote-is-not-undone-from-the-chat`; units `confirm_checks_the_agent_again` (each row, a rule added meanwhile, and an allow added meanwhile), `a_stranger_learns_nothing_from_confirming` (existing, with an allow chore)
Contract: 409 on `POST /v1/approvals/{id}/decide` (CH-R120). Status: met

| What is wrong | Text of the 409 |
|---|---|
| The draft is gone or isn't theirs any more | "You can't change this agent any more. Nothing was changed." |
| The sign-in may not write drafts | "This sign-in may not change agents. Nothing was changed." |
| The draft, the tool or a rule changed, so that the card isn't true any more | "This agent has changed. Refuse this card and ask again." |

**CH-R431** WHEN the checks pass THE SYSTEM SHALL write exactly one rule, `allow` for the exact target, in the agent's draft with the person's rights (`update_draft_permissions`), and then settle the row. The check of CH-R412 SHALL be made once more on the very draft that is written, in one step with the write, so that a rule saved in between is not replaced and no other change of the draft is lost. No other rule, no default, no released version and no running session changes. If that check or the write fails, the row and the answer SHALL be `failed` as today, never `applied`. The request SHALL never be sent to an admin or another owner.
Proves: `a-website-allowed-for-an-agent-works-after-its-release`; `a-tool-allowed-for-an-agent-is-saved-in-its-draft`; units `one_rule_is_written_and_nothing_else`, `a_rule_saved_in_between_wins`, `a_failed_write_is_not_applied`. Status: met

**CH-R432** WHEN the person refuses, the card runs out of time or the run is stopped THE SYSTEM SHALL change nothing in the draft.
Proves: `a-tool-allowed-for-an-agent-is-saved-in-its-draft` (refused); unit `a_closed_allow_card_writes_nothing` (time, stopped run). Status: met

**CH-R433** WHEN a run with an allow chore gets its receipt THE SYSTEM SHALL list it under `changes` as in CH-R150, with no other key. A yes whose write failed SHALL be listed with the result `failed`; today such a line is left out.
Proves: `a-website-allowed-for-an-agent-works-after-its-release`; unit `an_allow_chore_is_in_the_receipt` (applied, refused, failed). Status: met

### In Squrell App

**CH-R440** WHEN a chore card has `form: none` and changes a website or a tool THE SYSTEM SHALL draw it as in CH-R201, with the website or the tool's full name in large type, and offer **Approve** and **Refuse**. CH-R215 and CH-R216 SHALL be only for a secret: this card never says that an admin must finish it, and a 409 shows its reason, never a key form. CH-R202, R204 (refusals), R230 and R231 hold.
Proves: `a-website-for-an-agent-is-approved-on-the-card`; unit (app) `only a secret goes to an admin`. Status: met

**CH-R441** WHEN VAM accepts the yes THE SYSTEM SHALL read the row with the card's id in `GET /v1/change-requests?scope=mine&state=all`. If its state is `approved`, it SHALL say "Saved in the agent's draft. It works after the agent is released.", with a link to that agent's page. For a person who can't release it (`canReleaseArtifact`) it SHALL add "Ask someone who may release agents." The agent's id is the row's `agentUrn`. If the state is `failed`, it SHALL say "This couldn't be saved. Nothing was changed." If the row can't be read or found, it SHALL say "Approved. Look at the agent's page to see if it is saved", with a link to the list of agents.
Proves: `a-website-for-an-agent-is-approved-on-the-card`; unit (app) `the line follows the row` (approved, failed, not found, failed read)
Contract: `GET /v1/change-requests` as it is. Status: met

**CH-R442** WHEN `#/marketplace/agents/{id}` is opened, from a link or by reloading, THE SYSTEM SHALL open that agent's page. Today the address is accepted and the id ignored (`MarketplacePage.tsx`, `routeItemId`). An agent that isn't in the person's list SHALL show the list with "Agent not found". Review, My requests, Back and opening an agent from the list SHALL work as before.
Proves: `an-agents-address-opens-that-agent`; `Marketplace.test.tsx` and `MarketplaceAgentsList.access.test.tsx` (existing). Status: met

**CH-R443** WHILE the card is used at 390 pixels, with the keyboard or with a screen reader THE SYSTEM SHALL meet CH-R270.
Proves: `the-chores-card-works-on-a-phone-and-with-the-keyboard` (CH2's, with this card added). Status: met

**CH-R444** WHEN a chat is open in a workspace whose agent has a newer release (`updateAvailable` or `pinnedVersionYanked` in `GET /v1/spaces`) THE SYSTEM SHALL show above the chat "Agent updated, use {version}?" with one button, the banner the app already has (`AgentUpdateBanner`, with its own words for a withdrawn version). Pressing it SHALL call `POST /v1/spaces/{id}/agent-version` as it is, say "Updated." and read the workspace again. Nothing SHALL move without the press. WHEN a chat opens and the workspace was read over a minute ago, it SHALL be read again. WHILE a task runs or waits in any chat of the workspace the button SHALL be off and say "After the current task".
Proves: `an-old-workspace-moves-to-the-released-agent`; unit (app) `ChatPage.agentUpdate.test.tsx`
Contract: both routes as they are. Status: met

### Documentation

**CH-R450** WHEN CH4 merges into the lane THE SYSTEM SHALL describe the input, the refusals, the 409s and the receipt's lines in `docs/src/content/docs/orchestrator/change-proposals.md`, `docs/src/content/docs/security/run-receipt.md` and `docs/api/openapi.yaml`.
Proves: Unproven (documentation; `vam-e2e check` and the API file's checks run, the text is read in the spec review). Status: met

## New scenarios

VAM, process lane, `e2e/scenarios/`. They need an agent that belongs to the person and may use a shell, but no website.

| Id | What happens |
|---|---|
| `a-website-allowed-for-an-agent-works-after-its-release` | The agent is refused a website. The assistant asks, the person approves. A new chat with the released agent is still refused. After a release it gets through. The receipt lists the website |
| `a-tool-allowed-for-an-agent-is-saved-in-its-draft` | First the person refuses, and the draft is the same. In another chat they approve, and the draft has one more rule, with the others unchanged |
| `an-assistant-changes-only-the-persons-own-agents` | Someone else's agent, a hidden one, the assistant itself, a tool the agent doesn't have, and an assistant without the rule. Each gets its reason, and no card is made |
| `a-rule-the-person-wrote-is-not-undone-from-the-chat` | The draft refuses `*.bank.example`, and asking for `api.bank.example` is refused. For another website the card is made, the person then adds a rule against it, and approving gets 409 and changes nothing |

Squrell-App, in CH2's `e2e/chores-card.spec.ts`:

| Id | What happens |
|---|---|
| `a-website-for-an-agent-is-approved-on-the-card` | Exact decide body, no word about an admin, then the line and the link. A member who can't release reads whom to ask. A 409 keeps the card open |
| `an-agents-address-opens-that-agent` | From the link, after a reload, and with an unknown id. Then Back, an agent from the list, Review and My requests |
| `an-old-workspace-moves-to-the-released-agent` | The banner waits for the open card, then one press moves the workspace, and after a reload it is gone |

**Not proven by these tests.** A mocked VAM can't show that both sides agree, so once against a real node before the phase closes: ask, approve,
release from the link, and use the website.

## Beyond the design

None adds a route, a field in an agent file or a protocol.

| What | Requirement |
|---|---|
| An agent can be named by its name, and a wrong tool name gets close ones. The assistant has no list of another agent's tools | R401, R411 |
| Never the assistant itself, also when the person owns it | R402 |
| Only the general rule can be overruled. Today's `propose_change` replaces an exact rule | R412 |
| The card says what is true before and after, and that it counts for everyone who uses the agent | R420 |
| The person's sign-in must be able to write drafts, or the yes is refused. It isn't sent to someone else | R430, R431 |
| The pause after a refusal is for one agent and one target. CH-R108 has it for the target alone | R413 |
| More answers than the design's "Agent not found": not the owner, older kind of rules, another rule decides, allowed already | R401, R412 |
| The card names saved keys, and says who may release when the person can't | R420, R441 |
| The address of an agent's page opens that agent | R442 |

## Open for Roshan

May a line of an allow chore in the receipt's `changes` have one more key, `agent`, the id of the agent that changed? Recommended: yes,
because without it the line doesn't say whose rule changed. It is a new field, so it is not in this spec. A yes changes CH-R433, its unit test,
the first scenario and CH-R450. Until then the line has the change and the target, and the row in `GET /v1/change-requests` names the agent.

## Known limits

- A release takes everything in the draft, also earlier changes that were never released. The release window shows the changes of rules.
- Schedules and Apps that are fixed to an older version of the agent don't change with a release. A workspace doesn't either, until its owner presses the banner (CH-R444).
- A chat with the draft itself has the new rule at its next start, before any release.
- The website is allowed, but a secret for it is another chore.

## Where the build starts

- `chores.rs` and `change_proposal.rs` treat a chore that is not a secret as an account, and a chore as something that writes no draft. Each such place needs a third case: `plan`, `row_card`, `check_confirm`, `answer`, `needs_fresh_machine` (stays an account's), and `settle`, which marks every chore approved without writing.
- `post_decide` (`api/change_requests.rs`) skips the draft-write check for a chore. An allow chore never waits there, because it is never routed to anyone. Keep the check for these changes anyway.
- `CHORE_RULE_CHANGES` and `chores_spec` (`vam-runtime/src/outbox.rs`) hold what the tool offers.
- `write_draft_permissions` (`catalog_publish.rs`) reads and saves the draft in two steps, without one lock. CH-R431 needs one step.
- `receipt_line` leaves out a failed row.
- `apply_permission` finds a tool through the asking session, which doesn't know the other agent's tools. Use the row's `target`.
- App: `changeProposalJig.ts`, CH2's card, `MarketplacePage.tsx`, and `initialSelectedAgentId` of `MarketplaceAgentsList.tsx`.

## Order of release

With CH1 to CH3, in one release: the app, then the nodes, then the listing with the rule. An app with CH2 but not CH4 would say
"Send to an admin" on this card, so CH2 and CH4 go out together. Let open cards end before going back to an older VAM.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-27 | CH-R444, new | B | the coordinator, under Roshan's overnight instruction; Roshan has not read it yet | Squrell-App #164 | The try with a real node showed that the app had no way to move a workspace, so an allowed website stayed blocked there |

Checked on 2026-12-27 on the lane with the pins (CH5): the four VAM scenarios, the three of the app, and
once by hand with the app and a real node with a made-up website: asked, approved on the card, released from its link, and the website
answered in a new workspace and in an old one moved to the new version. An old workspace that wasn't moved was still refused.
Then once more for CH-R444: after the release the banner showed in the old workspace, one press moved it, and the website answered.
