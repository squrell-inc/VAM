---
feature: ask-colleague
code: AC
lane: feat/ask-colleague
phase: AC2
title: Answer and report back
status: shipped
shipped_on: 2026-12-08 (release PR to main)
approved_by: coordinator for Roshan (fast-track)
approved_at: 2026-12-07
design: design/ask-colleague.md (sections 2 state diagram and end-state table, 3 rows requests end columns, runs.source and notifications, 4 request_reply, request_decline, the reply fence, report back and the card, 6 receipts, 7 rows on replies, reports and ends, 8 Part 1 report back and opt-in rows, 9 row AC2, 10 decisions 3, 6, 7)
tracker: .cursor/workstreams/ask-colleague.md
new_routes: []                                        # none; design section 4 adds no route for AC2
changed_routes:
  - GET /v1/workspaces/{id}/threads/{thread}           # request.state can be replied, declined, expired or closed; endedAt
  - GET /v1/workspaces/{id}/threads/{thread}/messages  # author.kind person on a reply report; task_start source kind request
  - GET /v1/notifications                              # kinds request.replied, request.declined; request.received resolved by the end
  - GET /v1/notifications/{id}                         # the same, plus the reply or decline reason, labelled
  - GET /v1/me/notification-prefs                      # accepts and returns the two new kinds
  - PUT /v1/me/notification-prefs                      # the same
  - POST /v1/agents/{urn}/release                      # 400 for an allow rule on builtin:request_reply or builtin:request_decline
locked_decisions_relied_on:
  - Design decision 3 (owner, 2026-12-05): an unanswered request expires after 14 days; the asker is told with request.declined, reason expired. No nudges, no deadlines.
  - Design decision 6: decline only through the assistant; no Decline button. Decision 7: text only, no files.
  - Design section 2: each request ends once (replied, declined, expired, closed) and reports once; asking again makes a new request.
  - Design section 4: request_reply and request_decline are offered only with a rule of exactly `ask`, release refuses `allow`, and vamd always shows the card. Reply reports are queued as soon as the request ends, wait for no receipt, never join delegation reports or each other, and the restart sweep covers both kinds.
  - Design section 7: the reply is stored before the tool answers; a second reply or decline is request_closed; the asker's report queues, never steers, and Stop never drops it; an undeliverable report is the outbox event request.reply_undelivered.
  - AC1 (approved 2026-12-07): the requests table with every design section 3 column (tracker AC1 O3), OriginKind request and origin_request_id, request.received, the vam.request Jig, the forced-card gate of AC-R33, typed errors `<code>: <advice>`, names neutralised, person = `{userId, label, username}` read when a response is built.
  - PA3: report back (PA-R224 to R230): one report per source, conditional reported_at, queued never steered, kept by Stop, undelivered as an outbox event; no run.finished for report runs (PA3 decision 12); receipts carry ids and digests only (PA3 decision 9).
---

# AC2: Answer and report back

Notes: line numbers are `feat/ask-colleague` at `87c2957`. AC1 is approved but not built; this
spec names AC1's pieces by requirement, not by line. "End" means a request leaves `open`.
"The asker" is the request's `from_user_id`, "the recipient" its `to_user_id`.

## Intent

The recipient's assistant answers a request, or declines it, once she approves the exact text on
a card. An unanswered request expires after 14 days, and one she can no longer receive is
closed. Each end is stored once, clears her `request.received`, tells the asker with
`request.replied` or `request.declined`, and queues one report task in the thread the ask came
from, where the asker's assistant explains it, shown as written by her. Receipts link the asking
run, the replying run and the report run.

## Out of scope

- Squrell App: request card states, "From" bubbles, the two notification kinds in the drawer
  (AC3b). The Squrell PA 1.2.0 listing with the three tools on `ask` (AC4).
- Nudges, deadlines, a Decline button, files, sender blocking (design decisions 3, 5, 6, 7).
- Any new route, proto message or CLI command (Q8).

## Requirements

**AC-R43** WHEN a session starts THE SYSTEM SHALL offer the host tool `request_reply` (`text`)
only when the agent has a tools rule of exactly `ask` on `builtin:request_reply`, and
`request_decline` (`reason?`) only with exactly `ask` on `builtin:request_decline` (as AC-R27),
with both schemas in the guest runtime beside `delegate_run` (vam-runtime/src/skills.rs:597,
tool list :711-712; `ask_person` arrives there in AC1); neither schema takes a request id.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker; Unproven (unit tests:
vam-orchestrator::request_reply::tests::offered_only_with_an_exact_ask_rule,
vam-runtime::skills::tests::reply_tool_schemas_take_no_request_id)
Contract: `request_reply` and `request_decline` input schemas
Status: met

**AC-R44** WHEN `POST /v1/agents/{urn}/release` releases an agent whose tools rules give
`builtin:request_reply` or `builtin:request_decline` the decision `allow` THE SYSTEM SHALL refuse
with 400 and release nothing, as AC-R28 does for `ask_person`.
Proves: Unproven (unit test: vam-orchestrator::api::catalog_release::tests::allow_on_the_reply_tools_is_refused)
Contract: POST /v1/agents/{urn}/release, 400
Status: met

**AC-R45** WHEN either tool runs THE SYSTEM SHALL find the request from the run's thread, never
from the arguments, and refuse, in this order: `not_a_request_thread:` when the thread has no
`origin_request_id` or the run's owner is not that request's recipient; `request_from_app:` in a
shared App's run or a run whose stored caller is an App key; `request_not_from_person:` when
`runs.source` is not NULL (Q1); `request_closed:` when the request is no longer `open` (the first
end stands); a typed error when `text` is empty after trimming or over 8 KiB, or `reason` is over
500 characters. A refusal shows no card.
Proves: the-reply-tools-work-only-in-a-request-thread, a-colleague-declines-and-the-asker-is-told
(`request_closed`); Unproven (unit test: vam-orchestrator::request_reply::tests::checks_refuse_in_order_with_no_card)
Status: met

**AC-R46** WHEN a call passes AC-R45 THE SYSTEM SHALL show the recipient an approval card,
whatever the policy says, with no "always" choice and no remembered allow (the AC-R33 gate):
"Reply to {label} (@{username})" and the exact text, or "Decline the request from {label}
(@{username})" and the reason or "No reason given", names neutralised. On Deny it SHALL store
nothing and the request stays `open`; on Allow it SHALL run AC-R45 again.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-denied-reply-leaves-the-request-open
Status: met

**AC-R47** WHEN the recipient allows and the checks still pass THE SYSTEM SHALL, in one
transaction: move the request from `open` to `replied` (with `reply`, `reply_digest` sha256 of
the text) or `declined` (with `reason`), set `replied_run_id` and `ended_at`; resolve her open
`request.received` with reason the end state; and record the asker's notification (AC-R49). Only
after the commit SHALL the tool answer `{requestId, state}`; a replay of the same call answers the
same; a request that ended meanwhile gets `request_closed:` and none of the writes.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-colleague-declines-and-the-asker-is-told;
Unproven (unit test: vam-orchestrator::request_reply::tests::the_end_is_one_step_and_stored_before_the_answer)
Status: met

**AC-R48** WHEN vamd starts and on each receipt sweep (bin/vamd.rs:647, :1046) THE SYSTEM SHALL
end every `open` request that is due, in the same one-step write as AC-R47 without a run:
`expired` when it was created 14 days ago or more (fixed, decision 3; Q4); `closed` when the
recipient is deactivated, the request thread's Space is gone, or she may no longer use that
Space's agent (`agent_usable`, delegation.rs:1466). A request whose recipient picked another
primary agent stays `open`.
Proves: a-request-to-a-colleague-who-is-deactivated-is-closed-and-reported; Unproven for the
other cases (unit tests: vam-orchestrator::requests::tests::an_open_request_expires_after_14_days_once,
vam-orchestrator::requests::tests::closed_when_the_space_is_gone_or_the_assistant_unusable_not_when_the_primary_changes)
Status: met

**AC-R49** WHEN a request ends THE SYSTEM SHALL record for the asker `request.replied` (end
`replied`) or `request.declined` (the other three), both `info`, verb `open`, subject the request
id, target the asker's thread, added to `Kind::ALL` (notifications.rs:68) and the preferences;
stored title and body are host text without the recipient's words. Reads SHALL render the title
from the recipient's id: "Reply from {label}", "{label} declined your request", "Your request to
{label} expired", "Your request to {label} could not be delivered". Only
`GET /v1/notifications/{id}` SHALL attach her reply or reason, whole, labelled "Approved by
{label}, not checked by VAM", in the existing `agentText {label, text}` field, whose 500-character
cap (api/notifications.rs:26) SHALL NOT apply to `request.received`, `request.replied` and
`request.declined` (Q3); a `request.declined` detail SHALL carry its reason, one of `declined`,
`expired`, `closed` or `undeliverable` (design section 2). `request.received` becomes a decision kind (Q2).
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-colleague-declines-and-the-asker-is-told,
a-request-to-a-colleague-who-is-deactivated-is-closed-and-reported
Contract: GET /v1/notifications, GET /v1/notifications/{id}, GET and PUT /v1/me/notification-prefs
Status: met

**AC-R50** WHEN a request ends THE SYSTEM SHALL queue exactly one report run (a conditional
`reported_at` with the insert, as delegation/report.rs:394) on the asker's Space and thread from
the row, as the asking run's caller, stored as a `QueuedCaller` in a `requests.caller_json` column
when the request is made (as `delegations.caller_json`, delegation.rs:89-97, report.rs:302) and
re-checked live (Q5) and that Space's agent, with
`runs.source = request:<requestId>`; it SHALL NOT wait for the replying run or any receipt, SHALL
NOT join a delegation report or another reply report (each is its own run, started in `ended_at`
order), SHALL queue behind a live task and never steer, SHALL survive a Stop (today's exclusion is
`delegate:` and `report:` only, inbox_store.rs:363-366), and gets no `run.finished`
(notifications.rs:1122).
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-reply-to-a-busy-asker-waits-and-survives-a-stop;
Unproven (unit test: vam-orchestrator::requests::tests::reply_reports_never_join_and_start_in_end_order)
Status: met

**AC-R51** WHEN vamd starts and on each receipt sweep THE SYSTEM SHALL queue the report of every
ended request with no `reported_at`, beside `queue_due_reports` (bin/vamd.rs:647, :1046), so a
restart between the end and the report still reports once.
Proves: Unproven (unit test: vam-orchestrator::requests::tests::the_sweep_reports_ended_requests_once_after_a_restart)
Status: met

**AC-R52** WHEN the report cannot be delivered, at queue or at start (asker deactivated, the
asker's Space or thread gone, or the asker may no longer use that Space's agent) THE SYSTEM
SHALL start no report, set `reported_at`, and append the outbox event
`vam.v1.request.reply_undelivered` (the design's `request.reply_undelivered`, with the `vam.v1.`
prefix by the delegation precedent, report.rs:36) `{requestId, fromRunId, reason}` (host ids only) on the asking
run; the asker's notification stays readable.
Proves: Unproven (unit test: vam-orchestrator::requests::tests::an_undelivered_reply_is_an_outbox_event)
Status: met

**AC-R53** WHEN the report task starts THE SYSTEM SHALL give it the user message
`<vam:reply from="{label} (@{username})" request="{id}" outcome="{end state}">`, then for
`replied` "Approved by {label}, not checked by VAM:" and the text; for `declined` "Declined by
{label}." and, when given, "Reason given, not checked by VAM:" and the reason; for `expired` "No
answer in 14 days; the request expired."; for `closed` "The request could not be delivered to
{label}."; then `</vam:reply>`; names and text neutralised (delegation/report.rs:168) (Q6).
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-colleague-declines-and-the-asker-is-told,
a-request-to-a-colleague-who-is-deactivated-is-closed-and-reported; Unproven (unit test:
vam-orchestrator::requests::tests::the_reply_fence_is_neutralised_for_each_outcome)
Status: met

**AC-R54** WHEN the asker reads their thread's messages THE SYSTEM SHALL give the report's user
message `author {kind: person, userId, label, username}` naming the recipient (label read when
the response is built; today every user message reads `you`, api/threads.rs:189) in both views,
and its `task_start` `detail.source` `{kind: request, requestId, outcome}` (grants.rs:184-189);
WHEN the recipient reads the request thread THE SYSTEM SHALL show `request.state` as the end
state and `request.endedAt`.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages (`MessageAuthor`, task_start source);
GET /v1/workspaces/{id}/threads/{thread} (`ThreadRequest`)
Status: met

**AC-R55** WHEN a request ends THE SYSTEM SHALL update the asker's `vam.request` card in place
(`card_id` the request id) on the asking run to the end state, even when that run has ended, as
delegation cards follow their child (delegation.rs:1772); the Jig's `state` holds `open`,
`replied`, `declined`, `expired` and `closed`.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker, a-request-to-a-colleague-who-is-deactivated-is-closed-and-reported
Status: met

**AC-R56** WHEN receipts are issued THE SYSTEM SHALL add, as `delegations` and `requestReports`
are (receipt.rs:944-979): on the replying run `replies [{requestId, fromUserId, decision,
textDigest}]` (`decision` `replied` or `declined`; `textDigest` absent for a decline without a
reason), beside its approval; on the report run `requestReply {requestId, outcome,
repliedRunId}` (`repliedRunId` absent for `expired` and `closed`), linked by run id, not digest
(design section 6). Ids and digests only, never text.
Proves: a-colleague-answers-and-the-reply-comes-back-to-the-asker; Unproven (unit test:
vam-orchestrator::receipt::tests::replies_and_request_reply_are_ids_and_digests_only)
Status: met

**AC-R57** WHEN the AC2 release PR is opened THE SYSTEM SHALL document in `docs/api/openapi.yaml`
`person` in `MessageAuthor.kind` (today `[you, your_agent]`, :5720) with `userId` and `username`,
task_start source kind `request`, the five `ThreadRequest.state` values and `endedAt`, and the two
kinds; regenerate the TypeScript SDK types; and add the two kinds to the notifications page and
`replies` and `requestReply` to `docs/src/content/docs/security/run-receipt.md`.
Proves: Unproven (no CI check compares responses with openapi.yaml; `npm run check:gen` keeps the SDK in step)
Contract: docs/api/openapi.yaml
Status: met

## Scenarios to add (pending)

All start from AC1's world: an asker and a colleague whose assistants carry
`builtin:ask_person: ask`, the colleague's also `builtin:request_reply: ask` and
`builtin:request_decline: ask`, and an open request made as in
`the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`.

- `a-colleague-answers-and-the-reply-comes-back-to-the-asker`: the colleague writes in the request
  thread; her assistant calls `request_reply`; the card shows "Reply to", the asker's username and
  the exact text, with no "always"; she allows; the tool answers `replied`; her `request.received`
  is resolved and the thread reads `request.state: replied` with `endedAt`; the asker has one
  `request.replied` titled "Reply from …" whose detail attaches the text; one report task runs on
  the asker's thread with `<vam:reply` and `outcome="replied"`, its message reads
  `author.kind: person` naming her, its `task_start` source is `request`; the asker's card reads
  `replied`; her run's receipt `replies[]` and the report's `requestReply` hold ids and digests,
  no text; no `run.finished` for the report run.
- `a-colleague-declines-and-the-asker-is-told`: her assistant calls `request_decline` with a
  reason; she allows; the asker has `request.declined` with the reason in its detail and a report
  with `outcome="declined"`; a later `request_reply` in that thread gets `request_closed`, no card.
- `a-denied-reply-leaves-the-request-open`: she denies the reply card; the request stays `open`,
  `request.received` stays open, and the asker has no notification and no report.
- `the-reply-tools-work-only-in-a-request-thread`: `request_reply` and `request_decline` in the
  colleague's ordinary thread get `not_a_request_thread`, no card.
- `a-reply-to-a-busy-asker-waits-and-survives-a-stop`: the asker's Space has a live task when she
  replies; the report queues behind it and is not steered in; the asker stops the live task; the
  report task still runs afterwards, once.
- `a-request-to-a-colleague-who-is-deactivated-is-closed-and-reported`: an admin deactivates the
  colleague; within the sweep the asker has `request.declined` titled "… could not be delivered",
  the card reads `closed`, and one report with `outcome="closed"` runs on the asker's thread.

Existing scenarios that must stay green: AC1's seven
(`a-member-finds-colleagues-by-name-to-tag`, `a-tag-that-is-not-a-colleague-is-refused`,
`the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`,
`a-denied-request-sends-nothing`, `the-assistant-cannot-ask-someone-who-was-not-tagged`,
`a-tag-sent-to-a-busy-assistant-counts-in-that-task`, `a-colleague-with-no-assistant-cannot-be-asked`),
`the-assistant-hands-work-to-another-agent-and-reports-back`,
`waiting-reports-survive-a-stop-and-arrive-as-one-task`,
`a-queued-delegation-whose-access-is-removed-reports-not-started`,
`a-delegation-to-a-busy-space-waits-its-turn`, `a-delegated-agent-cannot-delegate-again`,
`a-scheduled-assistant-hands-work-off-and-reports-back`,
`a-scheduled-hand-off-to-a-busy-space-waits-and-reports`,
`background-run-end-notifies-and-chat-turn-does-not`,
`notifications-are-never-shown-to-another-user`, `queued-message-runs-after-the-task`, and AC0's
scenarios.

## Open questions

Each carries a recommended answer; requirements that depend on one say so.

1. **Which runs may answer (AC-R45).** The design says who may call `ask_person` (depth one) but
   not the reply tools. Recommended: only a run the recipient started herself in the request
   thread (`runs.source` NULL), as `ask_person`; her assistant can still delegate research there
   and draft from the report in her next message. Allowing her report runs (`report:`) to answer
   too is wider than the design: **owner decision needed** if wanted.
2. **`request.received` as a decision kind (AC-R49).** Recommended: yes, so `/acted` cannot clear
   it and only the end does (decision 6: no Decline button); the hint reads "answer or decline it
   in the request thread". Its `resolvedReason` is the end state.
3. **Attached text length (AC-R49).** The tracker's AC1 default reuses `agentText {label, text}`,
   capped at 500 characters (api/notifications.rs:26), but a reply may be 8 KiB and a request
   4 KiB. Recommended: keep the `agentText` field and lift the cap for the three request kinds so
   the whole text attaches. No new field, so no contract-shape decision.
4. **Expiry override.** Recommended: none; 14 days is the owner's number (decision 3). Expiry is
   proven by a unit test with an injected clock, since e2e scenarios share one vamd and cannot
   wait or change its environment.
5. **Whose caller starts the report (AC-R50).** The `requests` row holds no caller copy.
   Recommended: the asking run's caller, copied into `requests.caller_json` when AC1 makes the row
   (as `delegations.caller_json`), re-checked live as
   PA3 reports are; a session caller needs no live session, a revoked personal key makes the
   report undelivered (AC-R52), as for delegation.
6. **Fence text for the other outcomes (AC-R53).** The design shows only `replied`. Recommended:
   the four lines in AC-R53, host text except her reply and reason; every outcome's author is the
   recipient, as the design's flow chart draws it.
7. **Sweep cadence (AC-R48).** Recommended: vamd start and each receipt sweep (every 5 seconds),
   with one query for due expiries and the close checks on open requests only.
8. **CLI.** Design section 9 says every phase includes its CLI, but AC2 adds no route or field a
   person sends. Recommended: no CLI change in AC2.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | AC-R37 (AC1) | A | orchestrator | this spec | The 500-character `agentText` cap does not apply to `request.received` either (its message may be 4 KiB); AC1 W3 lifts it with AC-R37. `requests.caller_json` is one more column in the table AC1 creates. |
| 2026-12-07 | AC-R54, R56, R57 (AC2 W3) | A | orchestrator | this wave | `MessageAuthor` is at `openapi.yaml:5813` and `you_author` at `api/threads.rs:188` (line drift only). `endReason` is carried by the `request.declined` notification detail (approved default), not by `ThreadRequest`: the thread read shows `state` and `endedAt`. The OpenAPI has no notification paths, so the two kinds are documented on the notifications page. Reply facts are `replies` on the replying run and `requestReply` on the report run, as AC-R56 words them. |
