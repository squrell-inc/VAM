---
feature: assistant
code: TM (TM1 uses TM-R1 to TM-R99)
lane: feat/assistant
phase: TM1 (size M)
title: Teams permissions, open slots and the "other people's words" pause
status: verified
approved_by: the owner, with all recommended answers, the points under "Beyond the design" included
approved_at: 2026-12-27
owner_page: https://claude.ai/artifact/DCyBL7gSvjMUwf3qMvE6Z5
design: design/teams-connector.md, the row TM1 of section 8 (approved by the owner, 2026-12-27); https://claude.ai/artifact/SFDCgYcQPqHytRJScm5n6F
amends:
  - design/connectors.md, what a renewal at Microsoft asks for, and CN-4.3 "exact paths" (both approved in the design, section 7)
  - spec/features/always-allow/1-saved-choices.md, AA-R20, only for the new cause (approved in the design, section 7)
depends_on: feat/chores merged into feat/assistant
tracker: .cursor/workstreams/assistant.md
repos:
  - VAM   # vam-spec, vam-orchestrator, vam-cli, vam-e2e, proto/, e2e/, docs/
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - VAM renews a Microsoft sign-in with the list the person signed in with (design section 9, question 1).
  - An allowed address may have one to three open slots, each for exactly one part (question 2).
  - The new pause `others` stops at a report. The other causes still travel (question 3).
  - Every kind of saved choice pauses for the whole chat, and a new chat starts clean (AA-R19).
---

# TM1: Teams permissions, open slots and the pause

Read against VAM `feat/chores` `9c616c3f` and Squrell-App `3e530cc`. Nothing was run.
Paths are in `crates/vam-orchestrator/src/`, unless they say otherwise. `skill_egress.rs`, `connection_envelope.rs` and `package.rs` are in `crates/vam-spec/src/`.

| Word | Meaning |
|---|---|
| List | The permissions a sign-in was made with, stored in `scopes_json` of `connector_connections` |
| Renewal | VAM gets a new access token with the stored refresh token (`refresh_connection`, `connectors.rs`) |
| Slot | `{id}` in an allowed address. It stands for one part between two slashes |
| Mark | `bringsOutsideWords` on a skill's tool: its answer may hold other people's words |
| Pause | Saved choices ("Always", "This run") don't count in a chat (`whose_words.rs`) |

## Intent

After this phase a skill can be built that reads and writes Teams. Mail goes on for everyone who is signed in. Nothing else changes for a person, because no published tool has a slot or the mark before TM2.

## Out of scope

- The Teams tools and the mark on the mail tools (TM2), `teams_send` and its card (TM3), the round (TM4), `open_thread` and `prepared` (TM5), the app (TM6).
- The mark for tools of an MCP server or a broker, and renewals of other connectors: both stay as today.

## The settled shapes

**The connector file**, `spec/connectors/microsoft-365.json`: `version` is `1.1.0`, and `provider.scopes` has 16 entries, the eight of today and then `Chat.Read`, `ChatMessage.Send`, `Chat.Create`, `Team.ReadBasic.All`, `Channel.ReadBasic.All`, `ChannelMessage.Read.All`, `ChannelMessage.Send`, `User.ReadBasic.All`.

**A tool in a skill's `manifest.json`:**

```json
{ "name": "teams_example", "bringsOutsideWords": true,
  "egress": [ { "binding": "graph", "host": "graph.microsoft.com", "methods": ["POST"],
                "paths": ["/v1.0/teams/{id}/channels/{id}/messages"] } ] }
```

In `proto/vam/v1/skills.proto` it is `bool brings_outside_words = 17` of `ToolSpec`. Left out means no.

**What a slot takes.** The part after one percent-decoding: 1 to 512 characters, letters, digits and `- _ . ~ : @ =` only, starting with a letter or a digit.

| Request to `/v1.0/chats/{id}/messages` | |
|---|---|
| `/v1.0/chats/19:abc@thread.v2/messages`, or with `%3A` and `%40`, or with `?$top=5` | Goes out |
| `/v1.0/chats/19:abc/members`, `/v1.0/chats/a/b/messages`, `/v1.0/chats/19:abc/messages/1`, `/v1.0/chats/messages` | Refused |
| `/v1.0/chats//messages`, `…/messages/` | Refused |
| A part with `%2F`, `%5C`, `\`, `%252F`, `%3F`, `%23`, `%00` or `$`, or one that is `.`, `..`, `%2e` or `%2e%2e` | Refused |

**The order of causes.** One row of `paused_marks` holds one cause. From weak to strong: clear, `others`, `unchecked`, then the four of today. Today a stored named cause is never replaced (`write_mark`). `others` must be, or it would hide a cause that has to travel.

## Requirements

Named units are in `vam-orchestrator` unless marked **spec** (`vam-spec`), **cli** (`vam-cli`) or **e2e** (`vam-e2e`). Scenarios need no real account: they use `mock-microsoft-login`, which already logs the `scope` of a renewal, and `mock-microsoft-graph`, which gets the four Teams addresses and an answer 403 for a missing permission.

### The connector

**TM-R1** WHEN a node starts THE SYSTEM SHALL offer Microsoft 365 as the settled file says, with the same `urn`, client id, sign-in kind, binding and host. It SHALL ask for no permission to edit or delete messages, or to read files.
Proves: unit (spec) `microsoft_365_asks_for_these_sixteen_permissions` (the whole list, compared). Contract: `GET /v1/connectors`, same fields, new values of `version` and `provider.scopes`. Status: met

**TM-R2** WHEN a node is updated to this version THE SYSTEM SHALL keep the connector switched on, the admin's recorded consent, and each person's connection with its list.
Proves: unit `an_update_of_the_built_in_file_keeps_consent_and_connections`. Status: met

**TM-R3** WHEN VAM renews a Microsoft sign-in, before a call (`refresh_if_due`) or for "check" (`check_connection`), THE SYSTEM SHALL ask for the row's list, without any entry that the file no longer has, and SHALL not change the stored list. A list that is empty or can't be read SHALL count as the file's list, as today.
Proves: `an-older-microsoft-sign-in-is-renewed-with-its-own-permissions` (step `connector-connect` gets a way to store the old list in the test node's database); `expired-microsoft-token-is-refreshed-before-the-call` (changed: a new sign-in asks for all 16); units `a_renewal_asks_for_the_rows_list` (old, empty, unreadable, an entry the file dropped), `a_renewal_keeps_the_rows_list`, `an_oauth_connector_still_asks_for_the_files_list`. Status: met

**TM-R4** WHEN a person signs in again THE SYSTEM SHALL store the file's list of now, in place of the old one, and use it from the next renewal on.
Proves: unit `signing_in_again_stores_the_new_list`. Status: met

**TM-R5** WHEN Microsoft answers a tool's request with 403 THE SYSTEM SHALL give the tool the status and the body, and leave the connection "connected", so mail goes on and nothing waits. So a Teams tool learns that the sign-in lacks a permission. Turning that into "Reconnect Microsoft 365 to use Teams" is TM2's work, in the skill.
Proves: `a-teams-request-without-permission-is-answered-and-mail-goes-on`. Status: met

### Open slots

**TM-R10** WHEN a skill is checked (`validate_tool_egress`: at publish, at the import of a listing and in `vam`) THE SYSTEM SHALL accept `{id}` as a whole part of an entry of `paths`, one to three times, when the first and the last part are fixed. It SHALL refuse any other brace, a fourth slot, and a first or last part that is a slot, with the existing code `egress_path` and words that name the rule. In `path_prefixes` there are no slots. An address without a slot SHALL be accepted or refused as today.
Proves: units (spec) `slot_rules` (one case for each rule, and the four addresses of the design), `addresses_without_a_slot_are_judged_as_before`. Status: met

**TM-R11** WHEN a request carries the connection's placeholder THE SYSTEM SHALL let it out for an address with slots only if it has the same number of parts, each fixed part is equal, and each slot's part is what a slot takes. Every check of today stays (`Target::parse`, `normalize_path`, method, host, binding). Anything else is refused before the token is read and before anything is sent.
Proves: `a-write-with-open-slots-reaches-one-chat-only` (one message goes out, then `/members` and a part with `%2F` are refused and the mock sees neither); unit (spec) `a_slot_takes_exactly_one_part` (every row of the table, for each slot). Status: met

**TM-R12** WHEN an address with slots is stored or compared THE SYSTEM SHALL use it as it was written. There SHALL be one matching function, `exact_admits`, for the node and for `vam connector test`. A stored address whose slots break TM-R10 SHALL let nothing out.
Proves: units (cli) `connector_test_uses_the_same_slots`, (spec) `a_bad_stored_slot_admits_nothing`, `a_session_keeps_its_slots`. Status: met

**TM-R13** WHEN an admin reads what a skill may reach, THE SYSTEM SHALL show the address with its slots. In the listing's text it SHALL add "where {id} is any one part" (`describe_reach`). The fields stay: `path` as written, `exact` true. For a skill without slots the summary and its digest SHALL not change. "Always" is saved for a tool and never for an address, and events and receipts name no address, so neither changes. An agent's refusal text shows the slots as written too, and is cut at 190 bytes as today (`outside_text`), so a long list is not shown whole.
Proves: units (spec) `a_slot_is_explained_in_the_reach`, `a_summary_without_slots_keeps_its_digest`. Contract: the listing's `egress[].text`, new words in an existing field. Status: met

### The mark

**TM-R20** WHEN a skill's tool has `bringsOutsideWords` THE SYSTEM SHALL accept only true or false, default false, for a tool with `localExec` or `hostExec`, and refuse the mark on a tool of an MCP server. It SHALL note the mark with the session's tool at start (`parse_skills_catalog`, a new column of `session_tool_catalog`, default no), read in both spellings a stored manifest can have (`bringsOutsideWords`, `brings_outside_words`). There, a value that is not true or false SHALL count as yes. The model SHALL not see the mark.
Proves: units (spec) `brings_outside_words_reads_and_defaults_to_no`, `a_bad_mark_is_refused`; `the_session_knows_which_tools_bring_outside_words` (both spellings, a bad value), `the_model_is_not_told_the_mark`. Contract: `SkillManifest.tools[].bringsOutsideWords`. Status: met

**TM-R21** WHEN a call of a marked tool is allowed THE SYSTEM SHALL write the pause `others` for the session's own run and its chat before it answers the machine, so before the tool can start and before its token can be used. The place is `handle_tool_intent_request_gated`, after the decision and before the journal. The call itself was decided without this pause. Every call decided after that is decided with it. A call the model asked for together with the marked one may be decided just before: it was written before the model could read the answer. A run with no chat gets only its own mark. A session with no run has no saved choices: its tools run and nothing is written.
Proves: `a-tool-that-brings-outside-words-pauses-saved-choices` (a saved "Always" works, then a marked tool runs, then the same call asks, also in the next message, and not in a new chat); unit `the_pause_is_there_before_the_answer`. Status: met

**TM-R22** WHEN the pause can't be written, or VAM can't find out the run or its chat, THE SYSTEM SHALL refuse the call as a fault of VAM's own (`tool_failure::check_fault`), so the tool doesn't run. Both rows are written in one transaction, or none, and nothing is kept in memory for later. So `pause` and `UnsavedMarks` are not used here: they write one row at a time, and a mark left in memory reads as "could not check", which would travel with a report.
Proves: units `a_marked_tool_does_not_run_without_its_pause`, `a_failed_pause_leaves_no_trace` (the second row fails: no row, nothing in memory). Status: met

**TM-R23** WHEN a call of a marked tool is refused, waits for a card or for a sign-in, or gets its old answer again THE SYSTEM SHALL write nothing new: the pause comes with the call that is allowed. WHEN a run goes on after a stop, a restart or on a kept machine THE SYSTEM SHALL keep its pause, because it is stored with the run and the chat. A script run while no call with a connection is open gets no token (`record_intent`), so running a skill's script by hand can't read around the mark.
Proves: units `only_an_allowed_call_pauses`, `the_pause_survives_a_restart_and_a_resume`, `a_script_run_by_hand_gets_no_token`. Status: met

### The new cause

**TM-R30** WHILE a chat is paused for `others` and nothing stronger THE SYSTEM SHALL treat saved choices as for the other causes, and give a card the reason "other people's words are in this chat: asks every time, a new chat starts clean". A card for a change to settings SHALL say "Someone else's words are in this chat.", its text of today (`words_note`, `chores.rs`). The new cause SHALL not make a run count as started by somebody else (`another_started`), and SHALL not touch what suspicious text does to memory.
Proves: the scenario of TM-R21 (the text); units `others_has_its_card_text`, `others_is_not_a_foreign_start`. Contract: `lockedReason`, a new text. Status: met

**TM-R31** WHEN a run or chat has more than one cause THE SYSTEM SHALL keep the strongest, in the order of "The settled shapes", in the row, in memory and in the answer of a check (`write_mark`, `Mark::stronger`, `Findings`, `check_session`). So `others` gives way to `unchecked` and to each of the four, and replaces none of them.
Proves: unit `a_stronger_cause_replaces_others` (every pair, in both orders, saved and read again). Status: met

**TM-R32** WHEN VAM checks a run that carries a report THE SYSTEM SHALL leave out `others` wherever it finds it by way of the report: on the child's run, its chat, and all that lies behind them (`links.rs`, `Link::Report`). Every other cause found there, and "could not check", SHALL count as today. A run or chat that is reached both by way of a report and in another way SHALL count in full. If the chat that gets the report has `others` of its own, it stays.
Proves: `a-report-leaves-the-outside-words-pause-behind` (the child reads with a marked tool and asks, its report arrives, and the first chat still uses its saved "Always"); units `others_stops_at_a_report` (also several joined reports, and a child's child), `suspicious_text_after_others_still_travels`, `unchecked_after_others_still_travels`, `reached_twice_counts_in_full`; `report_from_a_paused_run_pauses_the_reader` stays green. Status: met

**TM-R33** WHEN a run paused for `others` hands work down to another agent, starts a background job, or makes a schedule or a delayed message THE SYSTEM SHALL pass the pause on, as AA-R20 says for every cause. The same goes for a chat that continues in a new thread after an agent's update (`copy_chat_mark`).
Proves: unit `others_travels_on_every_way_but_a_report`. Status: met

**TM-R40** WHEN TM1 is built THE SYSTEM SHALL describe slots and the mark in `docs/src/content/docs/authoring/skill-manifest.md`, the new pause in `security/permissions.md`, and what a renewal asks for where the docs describe Microsoft 365.
Proves: Unproven (read in review). Status: met

## Which ways a pause takes

| Way | Today | `others` |
|---|---|---|
| Later runs of the same chat, and the chat after an agent's update | Travels | Same |
| Hand-off down, background job, schedule, delayed message | Travels | Same (R33) |
| Report back up | Travels | **Stops** (R32) |
| `read_threads`, memory, files, an App's data (`use_app`), a job's approved files | Nothing travels | Same: nothing. See "Beyond the design", 8 |

An App's button (`use_app`, UA-R25) and "This run" also ask in a chat with `others`, as with every cause.

## Older versions

- **An older node** refuses a listing with a slot (`valid_exact_path` allows no brace) or with the mark (an unknown field is refused, `json_to_proto`). See "For the next phases".
- **Going back to an older node:** its renewals ask for its file's eight permissions, so mail goes on. It reads `others` as "could not check", so those chats still ask.
- **The app** needs no change. It shows a new reason as it comes (`lockedLine`), and signs in with the permissions of `GET /v1/connectors`.

## For the next phases

- **TM2:** the listing says `requiresNode` with the first release that has TM1. Every tool that may read Teams, mail or meetings carries the mark. While a call is open, any program on the agent's machine can use that call's addresses, so a tool without the mark must not have an address that returns messages.
- **TM3:** `teams_send` looks for its own message in the chat, so it carries the mark too.

## Real test (by the owner, after the nodes are updated)

The permissions are at Microsoft and approved (design, section 8). A second Teams account is still needed.

1. With a sign-in from before the update, wait until the token has expired (over an hour), then search mail. **See:** it works, and nobody has to sign in.
2. Disconnect Microsoft 365, connect again. **See:** Microsoft asks nothing new or lists Teams, and mail works after another hour.
3. With a small test skill: write to the second account's chat, then to a channel, then reply to a post. **See:** all three arrive. So the characters of real ids fit a slot.
4. With the sign-in of step 1, before step 2, let the test skill list chats. **See:** note the exact answer. TM2 needs Microsoft's words for "missing permission", and an old sign-in may even work.

## Delivery

- `feat/chores` is merged into `feat/assistant` first. The first wave adds TM1 to the lane's tracker.
- **Waves:** 1, the connector (R1 to R5) and the slots (R10 to R13). 2, the mark and the cause (R20 to R33), then the docs. R31 comes before R21, so no chat is ever stored in the wrong order.

## Beyond the design

All approved as recommended on 2026-12-27. No route, response field or denial code is new. Two texts are (R13, R30).

1. **`others` is the weakest cause** (R31). The design doesn't say so. Without it, suspicious text found after a Teams message would be lost at the report. Recommended: yes.
2. **What a slot takes, and where it may stand** (R10, R11): only the characters ids use, and never the first or last part. A last slot would turn `/v1.0/me/{id}` into permission to send mail. Recommended: yes.
3. **A marked tool doesn't run when the pause can't be saved** (R22). Recommended: yes.
4. **A renewal leaves out a permission the file has dropped** (R3), so taking one out of the file still works for people who signed in earlier. Recommended: yes.
5. **"The list the person signed in with" is our own list, not Microsoft's.** VAM stores what its file says when the sign-in is saved. If the node is updated in the middle of a sign-in, the row may say 16 while the person agreed to 8. At worst they sign in again. Recommended: accept it. The cure would be a new field in `PUT /v1/connectors/{id}/connection`.
6. **How a Teams tool finds out** (R5): from Microsoft's answer. A list of needed permissions on each tool would be a new manifest field, and a card that waits would stop the 8:45 round. Recommended: Microsoft's answer.
7. **A connected account has no "Reconnect" button.** The app offers only Disconnect, then Connect (`connectorTileView`). Whoever disconnects before their admin has approved loses mail until then. Recommended: a "Sign in again" button in the app, with TM2. Not needed for the first test.
8. **Words can still walk around the pause** through `read_threads`, memory and files. That is so today for every cause. Recommended: leave it for later.
9. **The admin doesn't see the mark** when installing, nor when an update drops it. Showing it needs a new field in the listing's answer. Recommended: not now, because our own listings are reviewed.
10. **The description of the connector** says "Mail and calendar". Recommended: "Mail, calendar and Teams in the member's own Microsoft 365 account, through Microsoft Graph.", when TM2's listing is out.

11. **A mark in a stored listing that can't be read counts as yes** (R20). Recommended: yes, the careful side.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-27 | TM-R21 | A | the owner, with the build plan | #593 | In a run with no record of its own (never screened), the run gets `unchecked` and its chat `others`: the stronger cause stands (R31) |
| 2026-12-27 | TM-R31 | A | the owner, with the build plan | #593 | The four named causes don't replace each other in a row, as today. Only `others` and `unchecked` give way |
| 2026-12-27 | TM-R21, R23 | A | the owner, with the build plan | #593 | When the call's own record fails after the pause is saved, the call is refused and the pause stays |
| 2026-12-27 | TM-R3 | A | default of the breakdown | #589 | A list of which nothing is left, once dropped permissions are out, counts as empty: the file's list |
| 2026-12-27 | TM-R20 | A | default of the breakdown | #593 | The mark is refused with the validation code `outside_words_provider`, also on a `hostExec` tool that names an MCP server or a broker |
| 2026-12-27 | TM-R22, R31 | A | found in review | #593 | When a second check of a run can't save `others`, the run counts as `unchecked`, so its tools ask |
