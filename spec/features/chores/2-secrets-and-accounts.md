---
feature: chores
code: CH (CH1 uses CH-R100 to CH-R199)
lane: feat/chores
phase: CH1 (size M)
title: Secrets and accounts in VAM
status: verified
approved_by: the coordinator, under Roshan's instruction of 2026-12-26 19:16Z and 19:20Z, with another key type accepted at confirming (CH-R120), a new secret in every open chat (CH-R140), a fresh machine after an account (CH-R142), and the rule for three requests only (CH-R102)
approved_at: 2026-12-26T19:40:01Z
owner_page: https://claude.ai/artifact/Jb3XNH9Ysb8pex9Cvww8to
design: design/chores.md (approved by Roshan, 2026-12-26), sections 2 to 7 and 9; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
depends_on: spec/features/chores/1-simple-key-types.md (KT1), read here as if built
tracker: .cursor/workstreams/chores.md
repos:
  - VAM           # vam-spec, vam-runtime, vam-orchestrator, vam-network, vam-cli, e2e/, docs/
new_routes: []
changed_routes:
  - GET /v1/change-requests                  # three more fields in a row (design section 9, question 4)
  - POST /v1/change-requests/{id}/decide     # 409 "Save the value first"; its answer has the same row
  - POST /v1/approvals/{id}/decide           # 409 while the secret or the account isn't there yet
locked_decisions_relied_on:
  - A new secret is "only me" unless the person says it is for everyone (design section 9, question 1).
  - The agent's published rules must name the tool, and it must be the person's chosen assistant (question 3).
  - The admin list shows the website, who it is for and who asked, and an approval with no value is refused (question 4).
  - One website for each secret, over https only. A secret does not open a website (design section 5).
  - VAM writes the card. Only the reason is the agent's, and it is labelled so (design section 5).
  - A proposal is not decided from a notification, and "Always allow" is never offered (design/self-aware.md, S3).
---

# CH1: Secrets and accounts in VAM

Read against VAM `14382239` (code of rc.10, `ff093615`) and the KT1 spec. Nothing was run.

| Word | Meaning |
|---|---|
| Today's way | `propose_change` as it is now: on for a run through the switch `human.proposeChange`, and only for what the agent's skills declare |
| Chore | A proposal opened by the agent's own rule (CH-R100). Its row has `proposed_by`, and today's rows don't |
| The person | The one who owns the run and answers the card |
| Confirm | Approve the card. Refusing is always possible |

Paths are in `crates/vam-orchestrator/src/` unless they say otherwise.

## Intent

You ask your assistant to add a secret or connect an account. It fills in the form, and VAM checks it and writes the card. You type the
value or sign in outside the agent. VAM makes sure it is really there, and the same chat goes on with it.

## Out of scope

- Drawing the card, the form on it, and the same in the admin's list (CH2). Until then a card is answered through the routes or the CLI.
- The rule and the prompt in Squrell PA's listing (CH3). A website or a tool for another agent, and the input `agent` (CH4). `pin_app` (CH5).
- Other key types (KT2, KT3) and connector files (KT4). Changing or deleting a secret: that stays in Settings.
- Starting the assistant again when an admin finishes. MCP servers a person added by hand.

## The settled shapes

**In an agent file.** No new field. The rule is `{ target: "builtin:propose_change", decision: allow }` under `permissions.tools.rules`, as for `delegate_run` (`delegation.rs:312`).

**The call.** The new inputs are only for `SET_SECRET`. `auth` is KT1's field.

```json
{ "change": "SET_SECRET", "target": "bank/api", "reason": "To read your balance",
  "website": "api.bank.com", "forWhom": "me", "auth": { "type": "header", "headerName": "X-Api-Token" } }
```

**The card.** `vam.change_proposal` gets six optional fields. `title`, `target`, `effect`, `risk` and `reason` stay.

| Field | Value |
|---|---|
| `form` | `secret`, `connect`, or `none` (an admin must finish it) |
| `website`, `forWhom` | For a secret only. `forWhom` is `me` or `everyone` |
| `auth` | For a secret, when the agent gave one. It fills in the form, and never has a value |
| `agentName` | The asking agent's display name |
| `wordsNote` | VAM's line on whose words are in the chat. Absent when they are the person's |

**The row.** `change_proposals` gets `website`, `for_whom`, `proposed_by` and `auth`. In today's rows they are empty. For a chore of this phase, `agent_urn` and `proposed_by` are both the asking agent.

**The answer to the agent** is today's (`outcome`, `change`, `target`, `note`), and for a secret also `website`, `standIn` (`vamsec_bank_api`) and `header` (`X-Api-Token: vamsec_bank_api`).

**What the agent is told when VAM says no.** Nothing is stored, and no card is made.

| Case | Answer, after `propose_change: ` |
|---|---|
| Scheduled, started by another agent or a trigger, or an App's run | "A person must be in the chat." |
| No website, or not one exact public address | "Give one website, like api.bank.com." |
| The name, or its stand-in, exists already | "Choose another name. Changing a secret is done in Settings." |
| The name is kept for VAM | "This name is kept for VAM. Choose another name." |
| A wrong name, `forWhom` or `auth` | The rule, beginning with the field, such as `auth.headerName:` |
| Something that looks like a key | "Never put a key here. The person types it on the card." |
| No such connector | "There is no connector with this id." |
| The account is connected already | "Nothing to ask." |
| The connector is off for the company, or waits for an admin's consent | "An admin must switch it on first", with the link to the connectors page, `#/org-settings/connectors`. It isn't a full address, so it also works on the desktop |

## Requirements

Planned unit tests are in `vam-orchestrator` unless marked **net** (`vam-network`), **run** (`vam-runtime`), **spec** (`vam-spec`) or **cli** (`vam-cli`).

### Who may ask

**CH-R100** WHEN a run starts THE SYSTEM SHALL offer `propose_change` with the new inputs, also with the switch off, if all of these hold: the released version the run uses has a rule for exactly `builtin:propose_change` with `allow`; the person started the run themselves, not in an App or with an App key; and the agent is their chosen assistant (`primary_agent::resolve_primary`: their own pick, or else the company's default). A default, a pattern, an `ask` rule or a draft never opens it. The machine learns it from a run input that VAM writes, as for `delegate_agents` (`delegation.rs:428`). A value sent by a client is dropped.
Proves: `only-the-chosen-assistant-with-the-rule-offers-chores`; unit `the_rule_must_name_the_tool`; unit (run) `the_new_inputs_are_offered_only_for_chores`. Status: met

**CH-R101** WHEN the tool is called THE SYSTEM SHALL check all of CH-R100 again from its own records, with the person's role and key as they are now, and refuse if something can't be read. It SHALL refuse a run that no person started with the text in the table.
Proves: unit `a_chore_needs_a_person_and_their_assistant` (schedule, another agent, App, changed pick, unreadable run). Status: met

**CH-R102** WHEN only the rule opens the tool THE SYSTEM SHALL accept `SET_SECRET`, `CONNECT_CONNECTOR`, and `ALLOW_HOST`. In a run that may do chores, the first two are always chores, also with the switch on. `ALLOW_HOST` isn't one: with only the rule it always goes today's way for a website that no skill declares (this task only, today's card, an admin decides), also when a skill declares it. The other changes need the switch. In a run that may not do chores everything goes exactly as today, and a new input SHALL be refused with "Only the person's own assistant can ask for this."
Proves: units `the_rule_and_the_switch_open_different_things`, `a_new_input_outside_chores_is_refused`; `proposal-for-an-undeclared-connector-is-refused` (existing). Status: met

### Checking a proposal

**CH-R103** WHEN a secret is proposed THE SYSTEM SHALL take exactly one website, in lower case and without a dot at its end, that passes the check of a task-only site (`check_task_host`, `change_proposal.rs:1307`): a public name, with no scheme, path, port, IP address or `*`.
Proves: `a-chore-that-is-not-allowed-gets-its-reason`; unit `one_exact_public_website`. Status: met

**CH-R104** WHEN a secret is proposed THE SYSTEM SHALL take a name of 1 to 64 lower-case letters, digits, `-`, `_` and `/` that starts with a letter, ends with a letter or digit, and has no `//`. It SHALL refuse the names kept for VAM: `copies/` and `connector/`; the key of every model on the node and of the four built-in providers; every secret that the node's settings or an approved broker name; and the forms of name that a connection to an MCP server gives its own secrets (`<id>/auth-header`, `<id>/oauth/...`, `mcp_registry.rs:780`), unless a skill of the agent declares that very name.
Proves: `a-chore-that-is-not-allowed-gets-its-reason`; unit `names_kept_for_vam` (one case for each source). Status: met

**CH-R105** WHEN the person's own secrets or the company's have the name already, of any kind and in upper or lower case, or the same stand-in (`a/b` and `a-b`), or the stand-in is or begins with a connector's, THE SYSTEM SHALL give the one answer for a taken name. It SHALL not say which secret or whose, and nothing about another person's secrets or requests. That a company secret's name is taken can be guessed from this answer; a session with that secret's stand-in shows the same today. WHILE the same person has a card or an admin request open for the name, in any chat, THE SYSTEM SHALL say that it is waiting already.
Proves: `a-chore-that-is-not-allowed-gets-its-reason`; units `a_name_is_taken_by_its_stand_in`, `another_persons_secret_is_not_revealed`, `one_open_request_for_a_name`. Status: met

**CH-R106** WHEN `auth` is given THE SYSTEM SHALL check it with the one check of KT-R101, and take only the types `bearer`, `header` and `basic`, and refuse invisible or direction-changing characters in `username` (`plain`, `change_proposal.rs:1221`). WHEN a text of the call has the form of a known key THE SYSTEM SHALL refuse it. The forms, each at the start of a word: `Bearer ` and 16 or more token characters; `sk-` and 20 or more, with a digit among them; `ghp_` and 36; `AKIA` or `ASIA` and 16 capitals or digits; and `vam_sk_` or `vam_rg_`. A name like `task-board` or a stand-in is not one. No refusal SHALL repeat what was sent in `auth`. `auth` and `forWhom` may be left out: then the person chooses the type, and the secret is for `me`.
Proves: `a-chore-that-is-not-allowed-gets-its-reason`; units `a_key_in_the_call_is_refused_and_not_repeated` (each form, and words that only look close), `left_out_means_only_me`. Status: met

**CH-R107** WHEN an account is proposed THE SYSTEM SHALL accept any connector of the node, also one that no skill of the agent needs, if it is switched on and the person isn't connected or must sign in again. The state SHALL come from the same function as `GET /v1/connectors`. An unknown, connected or switched-off connector SHALL be refused with its text in the table.
Proves: `an-assistant-gets-any-account-connected-in-the-same-chat`; units `the_account_state_is_the_listed_one`, `each_refusal_has_its_text` (every row of the table). Status: met

**CH-R108** WHEN a chore passes its checks THE SYSTEM SHALL apply today's limits: three cards for each run, and no repeat of a refused target in that chat for 24 hours. WHEN a card is refused, runs out of time or its run is stopped, THE SYSTEM SHALL close it as today, keep a secret that was saved, and no longer count the name as waiting.
Proves: units `chores_keep_the_run_limit_and_the_pause`, `a_closed_card_frees_the_name`. Status: met

### The card

**CH-R110** WHEN a chore is stored THE SYSTEM SHALL write the card and the four columns from its own checked values, and park the run as today. `form` is `secret` when the person may save it (`me`, or `everyone` and they are an admin), `none` for `everyone` otherwise, and `connect` for an account. The card SHALL say who can use the secret: "any of your agents that may reach this website", or "any agent in your company that may". `agentName` is plain text of at most 80 characters. Only `reason` is the agent's free text, with today's rules.
Proves: `a-secret-added-from-the-chat-works-in-that-chat`; unit `the_card_is_written_by_vam` (each form). Status: met

**CH-R111** WHEN `whose_words::check_session` doesn't answer that the words are the person's THE SYSTEM SHALL say so in `wordsNote`: a colleague's words, suspicious text, someone else's words, or "VAM couldn't check whose words are in this chat".
Proves: unit `the_card_says_whose_words` (each answer). Status: met

**CH-R112** WHEN a proposal is made today's way THE SYSTEM SHALL write exactly the same card data, stored request and answer as before this phase, with none of the new fields, not even empty ones. In the built-in card the new fields SHALL be optional and shown only when present.
Proves: unit `todays_cards_keep_their_bytes` (each change, compared with recorded text); unit (spec) `the_new_card_fields_are_optional`; the active `proposal-*` scenarios. Status: met

### Confirming

**CH-R120** WHEN the person confirms THE SYSTEM SHALL, after today's check that they may decide this card and before anything is recorded, check that the thing is there now: an account is connected (CH-R107), and a secret is saved under the card's name, in the card's scope (for `me`, among the run owner's own secrets), of kind `egress`, with a key type, and with exactly the card's website. If not, it SHALL answer 409 with the text below, record no decision, and leave the card open and the run waiting. When and where the value was saved doesn't matter, so **Continue** works. The person may choose another key type on the form than the card's, and that is accepted.
Proves: `a-secret-card-waits-for-the-right-secret`; `an-assistant-gets-any-account-connected-in-the-same-chat`; units `confirm_checks_the_saved_secret`, `a_stranger_learns_nothing_from_confirming`
Contract: 409 on `POST /v1/approvals/{id}/decide`. Status: met

| What is wrong | Text of the 409 |
|---|---|
| Nothing under this name in the card's scope | "Save the value first", and "for you only" or "for everyone" |
| Another website, more than one, or a pattern | "Save it again with only this website:", and the card's website |
| Another kind, or no key type | "Save it again with a key type" |
| The account isn't connected | "Connect the account first" |

**CH-R121** WHEN the person confirms a chore THE SYSTEM SHALL check again that the agent exists, that they may use it, and that it is still their chosen assistant. If not, it SHALL answer 409 with the reason and change nothing. A saved secret stays.
Proves: `only-the-chosen-assistant-with-the-rule-offers-chores`; unit `confirm_fails_when_the_agent_is_gone`. Status: met

**CH-R122** WHEN the person confirms a secret for `everyone` and is not an admin THE SYSTEM SHALL send it to the admins and go on with the run at once, with `sent`. An admin finishes on their own card, as in CH-R120. The right is read at this moment, not from the card.
Proves: `a-company-secret-goes-to-an-admin-who-saves-it-first`; unit `an_admin_finishes_on_the_card`. Status: met

**CH-R123** WHEN a secret is `applied` THE SYSTEM SHALL give the agent the website, the stand-in and the one header line to write, from the saved key type. The line SHALL have only the header's name, the word `Bearer` or `Basic` where the type has it, and the stand-in. The user name and the text before the key are never told, because the person typed them and a key could be pasted there by mistake. It SHALL say if this agent can't reach the website yet, and how to ask for it. With `sent` it SHALL give the same, the header line only when `auth` was given, and say that nothing is saved yet.
Proves: `a-secret-added-from-the-chat-works-in-that-chat`; `a-secret-card-waits-for-the-right-secret`; unit `the_answer_follows_the_key_type`. Status: met

**CH-R124** WHEN a chore is decided from outside the app and the CLI, such as a notification, or with "Always allow" or "Allow for this run" (`remember`), THE SYSTEM SHALL refuse and leave the card open. `vam approve ls` and `vam change-requests ls` SHALL print the website and who it is for, and the CLI SHALL show the text of the 409.
Proves: `proposal-cannot-be-approved-from-a-notification` (existing); unit `a_chore_takes_no_standing_choice`; unit (cli) `a_chore_shows_its_website_and_for_whom`. Status: met

### When an admin must finish it

**CH-R130** WHEN change requests are listed THE SYSTEM SHALL give `website`, `forWhom` and `proposedBy` in each row, empty for a row made today's way, to the same people who see the row today. The row's `card.effect` SHALL also name the proposed key type and header name, never the user name.
Proves: `a-company-secret-goes-to-an-admin-who-saves-it-first`; unit `rows_made_todays_way_have_empty_fields`
Contract: `GET /v1/change-requests`, both scopes. Status: met

**CH-R131** WHEN an admin approves a company secret THE SYSTEM SHALL make the check of CH-R120 on the company's secret. If it fails, it SHALL answer 409 with the same texts, and the request SHALL stay open. After an approval the answer SHALL have no `next`, because no form is left to open.
Proves: `a-company-secret-goes-to-an-admin-who-saves-it-first`
Contract: 409 on `POST /v1/change-requests/{id}/decide`. Status: met

**CH-R132** WHEN two admins decide, or one decides twice, THE SYSTEM SHALL let one decision win and answer the other 409 "already decided", as today. The admin's key needs no right to write agent drafts, because no draft is written. Notifications stay as today: `change.requested` to every active admin and `change.decided` to the person, without the website, the settings or the reason.
Proves: `a-company-secret-goes-to-an-admin-who-saves-it-first`; unit `one_admin_wins_and_needs_no_draft_right`. Status: met

### Reaching a chat that is already open

**CH-R140** WHEN a request leaves a session THE SYSTEM SHALL use the network secrets its person (or App) has at that moment, with their websites and types. So a secret saved on a card, in Settings or by an admin works from the next request, in every open chat it belongs to. One request SHALL use one list from start to end, because the injection plan points into it by position. Today the list is read once (`brokers.rs:1309`); `with_live_task_allows` (`brokers.rs:1775`) shows how to read live. An App session still gets none.
Proves: `a-secret-added-from-the-chat-works-in-that-chat`; unit `a_new_secret_reaches_an_open_session`; unit (net) `one_request_uses_one_list`. Status: met

**CH-R141** WHEN that list changes THE SYSTEM SHALL not change which websites the session may reach: a request to a website the agent may not reach is refused before the secret is read. The stand-in of a secret deleted during the chat SHALL still be refused, not sent out as text.
Proves: units `a_new_secret_opens_no_website`, `a_deleted_secrets_stand_in_is_refused`. Status: met

**CH-R142** WHEN an account of a connector with an MCP server is confirmed THE SYSTEM SHALL go on with the run in a fresh machine, not in the parked one or its snapshot, because the tools are listed only when a machine starts (`seed_mcp_skills`, `manager.rs:2318`). The agent's rules still decide which tools it gets. Other connectors read the new sign-in at the next call, as today.
Proves: `an-assistant-gets-any-account-connected-in-the-same-chat`; units `an_mcp_account_resumes_in_a_fresh_machine`, `a_connection_made_after_the_source_exists_is_used` (existing). Status: met

### Records

**CH-R150** WHEN a run with chores gets its receipt THE SYSTEM SHALL list each one that the person answered under `changes`: change, target, website, for whom, who decided, and the result so far, which is `sent` while an admin hasn't decided. A run with none SHALL have no such key, so other receipts keep their digest. The secret's value or a sign-in SHALL never be in the row, the card, an answer, a notification, an event, the receipt or a log.
Proves: `a-secret-added-from-the-chat-works-in-that-chat`, `a-secret-card-waits-for-the-right-secret`, `a-company-secret-goes-to-an-admin-who-saves-it-first` and `an-assistant-gets-any-account-connected-in-the-same-chat`, each with `secret-absent`; units `a_receipt_without_chores_is_unchanged`, `a_sent_chore_is_in_the_receipt`. For logs: Unproven (no scenario reads them; the review checks each log line that is added). Status: met

**CH-R151** WHEN CH1 merges into the lane THE SYSTEM SHALL describe the rule, the inputs, the refusals, the 409s and the three fields in `docs/src/content/docs/orchestrator/change-proposals.md` and `docs/api/openapi.yaml`, where `GET /v1/change-requests` is missing today.
Proves: Unproven (documentation; `vam-e2e check` and the API file's checks run, the text is read in the spec review). Status: met

## New scenarios

VAM, process lane, `e2e/scenarios/`. They need: a world piece for an assistant with the rule, a shell and one website it may reach; KT1's mock service; and a
step that saves a secret with `auth` while a card waits.

| Id | What happens |
|---|---|
| `a-secret-added-from-the-chat-works-in-that-chat` | The assistant proposes a secret, the member saves it and confirms. In the same run and session, the next call carries the key in the right header. The receipt lists the change, and no form of the key is anywhere |
| `a-secret-card-waits-for-the-right-secret` | Confirming with nothing saved gets 409, and the run still waits. So does a value saved for another website. Saved again with the right website and another key type, it is accepted, and the agent gets the saved type's header |
| `only-the-chosen-assistant-with-the-rule-offers-chores` | An agent with the rule that isn't chosen, and a chosen one without the rule, don't have the tool. Then the member picks another assistant while a card waits, and confirming fails |
| `a-chore-that-is-not-allowed-gets-its-reason` | An address with a path, a model key's name, a name that exists, a colliding stand-in and a key in `auth` are each refused with their reason. No card is made |
| `a-company-secret-goes-to-an-admin-who-saves-it-first` | A member's request for everyone is sent, and the run goes on. The admin sees the website, for whom and who asked. Approving gets 409 until the company secret is saved, then 200, then 409 for a repeat. The member is notified and can't decide it |
| `an-assistant-gets-any-account-connected-in-the-same-chat` | The connector has an MCP server, and no skill needs it. Confirming before the key is entered gets 409. After it, the run goes on in a fresh machine that lists the connector's tool, and uses it |

## Beyond the design

Needed to make the approved design work. None adds a route, a field in an agent file, or a protocol.

| What | Requirement |
|---|---|
| Only an `allow` rule for exactly this tool, in a released version | R100 |
| The rule opens three changes. A secret and an account are then always chores. The other two changes still need the switch: a marketplace agent has no draft, and switching a connector on is a link | R102 |
| The rules for a name, the names kept for VAM, and one answer for every collision | R104, R105 |
| Texts that look like a key are refused. VAM can't know every key, and what the agent wrote is already in its chat | R106 |
| `auth` on the card too, so that the form is filled in. The person may save another key type | The card, R120 |
| 409 also on the person's own card, which stays open. The CLI shows the website, and an admin's key needs no draft right | R120, R121, R124, R132 |
| The list of secrets is live in every open chat, and a deleted one is still refused | R140, R141 |
| A fresh machine after an MCP account is connected | R142 |
| The admin's row names the key type and header in its text. The agent is told if it can't reach the website yet | R123, R130 |
| `changes` in the receipt, next to `taskHosts` | R150 |

## Order of release

KT1, then CH1 on the nodes, then the app with CH2, and the listing with the rule last (CH3). Until a listing has the rule, nobody gets the new card.
A chosen assistant that has this exact rule already gets chores as soon as its node is updated, so look for one first. An app older than CH2 can't draw the card: it closes after an hour.
An older VAM on the same database would approve a waiting chore without the check, so let open cards and requests end before going back.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-26 | CH-R107 | A | the coordinator, under Roshan's instruction of 2026-12-26 | #569 | The refusal's link is always `#/org-settings/connectors`, from the CH2 spec, and not the app's full address |
| 2026-12-26 | CH-R106 | A | the coordinator, under Roshan's instruction of 2026-12-26 | #569 | The agent may propose only the three types of KT1, which this spec was written for. A token type sends the value to a second address, and an agent must not choose it unseen. The person may still save any type (CH-R120) |
