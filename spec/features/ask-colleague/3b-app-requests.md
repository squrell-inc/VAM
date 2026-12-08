---
feature: ask-colleague
code: AC
lane: feat/ask-colleague
phase: AC3b
title: App requests
status: shipped
shipped_on: 2026-12-08 (release PR to main)
approved_by: coordinator for Roshan (fast-track)
approved_at: 2026-12-07
design: design/ask-colleague.md (sections 2, 4 "Jig card and app" and the route table, 6 "Names can't impersonate", 9 row AC3b, 10 decisions 1, 6, 7, 8)
tracker: .cursor/workstreams/ask-colleague.md (AC3b section made at /build)
new_routes: none     # AC3b adds no vamd route, field or protocol
changed_routes: none # it reads only the JSON AC1 and AC2 froze (1-tag-and-send.md, 2-answer-and-report-back.md)
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - The person picks the recipient with an @ picker in the app; the request goes through the asker's assistant, with an approval card every time (design section 10 decision 1).
  - Decline only through the assistant, no Decline button (decision 6). Text only, no files (decision 7). A tag counts only in the task that carried it (decision 8).
  - "`GET /v1/people?q=` (2 to 64 characters, `runs:write`) answers `{people: [{userId, label, username, hasAssistant}]}`, at most 5, never the caller; 400, 403 for an App key, 429 over 60 a minute (AC-R19 to AC-R21)."
  - "`mentions: [{userId}]` sits beside `spec` on `POST /v1/runs` (proto `CreateRunRequest.mentions`), at most 4, on a new task or a message to a live task; 400 `mention_invalid:` starts, queues or steers nothing (AC-R22 to AC-R24)."
  - "Thread messages read `mentions [person]` on a person's message (AC-R26) and `author {kind: person, userId, label, username}` on a reply report's user message, with `task_start` `detail.source {kind: request, requestId, outcome}` (AC-R54)."
  - "A request thread reads `origin {kind: request, fromUser: person}` and `request {requestId, from: person, message, state, createdAt, endedAt?}`, never the asker's ids, and is listed before its first run (AC-R35, AC-R54)."
  - "The request fence `<vam:request …>`…`</vam:request>` precedes the recipient's first message (AC-R36); the reply fence `<vam:reply …>`…`</vam:reply>` is the report's user message (AC-R53)."
  - "`vam.request` is a display-only host card (`outbox.card`, `source: host`), keyed and updated in place by `card_id` = request id, states `open`, `replied`, `declined`, `expired`, `closed`, direction `sent` or `received`, no recipient ids (AC-R38, AC-R55; AC1 Q9)."
  - "Notification kinds `request.received` (action, decision kind: `/acted` answers 409 `decide_required`), `request.replied` and `request.declined` (info); titles rendered by the server; only the detail attaches the text, whole, in `agentText {label, text}` (AC-R37, AC-R49; AC2 Q2, Q3)."
  - The three tools' approval cards carry `alwaysOffered: false` (AC-R33, AC-R46).
  - "A person is `{userId, label, username}`; the app names people with AC3a's one rule and component (AC-R102, `src/types/person.ts`)."
  - App tests run in the Squrell-App PR test workflow (`.github/workflows/pr-tests.yml`; PA4 owner decision 11).
---

# AC3b: App requests

Notes:

- **Depends on AC1 and AC2 JSON, not their builds.** Scenarios run against a mocked vamd, so AC3b
  builds beside AC1 and AC2. Two pieces wait for VAM code: the `vam.request` card file
  (`spec/jig/builtins/request.json`, AC1 W2) that the app vendors (Q6), and one pass on JSON
  captured from the VAM lane, which closes the phase. AC3b also reuses AC3a's `personLabel` and
  `PersonName` (AC3a W1).
- **How proofs run.** `yarn test` (vitest) and `yarn test:e2e --project='Desktop Web'
  e2e/ask-colleague.spec.ts` (Playwright against `yarn dev`, vamd mocked). CI runs them once the
  file is in `E2E_SPECS` (`.github/workflows/pr-tests.yml:26-30`). No Rust change: the people list
  goes through the existing `vamd_get` command (`src-tauri/src/lib.rs:389`) and `create_run`
  passes the body through (`lib.rs:1440`).
- **Scenario names.** Playwright test titles in a new `e2e/ask-colleague.spec.ts`, with a stateful
  mock `e2e/fixtures/askColleagueMock.ts` in the style of `e2e/fixtures/myAssistantMock.ts` (404
  and recorded for any path off its allowlist). Requirement ids never appear in test or fixture
  files.
- File and line references are Squrell-App `feat/ask-colleague` at `0c4f596` unless they name VAM or say otherwise; `MessageAuthor` was re-checked at head `e87b063` (`src/types/vam.ts:1648`). Re-check every line at /build.

## Intent

A person types @ in the chat composer, picks a colleague by name, and sends the message with that
tag. The asker's thread shows a request card that follows the request to its end, and the reply
arrives as a "From …" bubble. The colleague gets a "Request from …" notification that opens a
request thread with the request card and a badge. The app reads only what AC1 and AC2 froze.

## Out of scope

- Any vamd change (AC1 and AC2 own every route and field).
- The Squrell PA 1.2.0 listing with the three tools on `ask` (AC4). Until AC4 no released agent
  offers `ask_person`, so a tag reaches the assistant only as a host line.
- A Decline button, files, nudges, sender blocking (design decisions 3, 5, 6, 7).
- New approval card UI: the three tools' cards are drawn by today's `HitlActionCard`.
- A request badge in the sidebar thread list (the thread's label already reads "Request from …").
- Names outside requests (AC3a). Mobile (Maestro) flows; the same components serve them.

## Requirements

### Picker and tags

**AC-R200** WHEN the person types `@` followed by 2 to 64 characters, with no line break, before
the caret in the composer (`src/components/dashboard/DashboardChatView.tsx:1803`) THE SYSTEM SHALL call
`GET /v1/people?q=` (web `apiGet`, desktop `vamd_get`; 250 ms debounce, the latest answer wins) and
list up to 5 people by name (AC-R102) with the username as a second line. A person with
`hasAssistant: false` is greyed with "can't receive requests yet" and cannot be picked (Q2). No
match reads "No one found"; 429 reads "Too many searches. Wait a moment."; any other error
"Could not search people." Arrow keys move, Enter or a click picks, Escape closes, and Enter while
the list is open never sends.
Proves: a-member-tags-a-colleague-from-the-composer, the-picker-explains-itself; Unproven (unit tests:
src/services/people.test.ts::parsePeople keeps label, username and hasAssistant and drops malformed rows;
src/utils/mentions.test.ts::the query is the text after the last @ before the caret, 2 to 64 characters;
src/components/dashboard/MentionPicker.test.tsx::429 reads "Too many searches. Wait a moment.";
::an empty answer reads "No one found"; ::any other error reads "Could not search people.";
::Escape closes the list and Enter picks without sending; ::six answers draw five rows)
Contract: GET /v1/people, 200, 429
Status: met

**AC-R201** WHEN the person picks someone THE SYSTEM SHALL replace the typed `@query` with
`@{label} `, and add a chip with the name and a remove control above the text box; the chips are
the tags (Q8). A person is tagged once; a fifth pick is refused with "Up to 4 people per
message". Chips clear when the message is accepted and stay with the draft when it is not.
Proves: a-member-tags-a-colleague-from-the-composer; Unproven (unit tests:
src/utils/mentions.test.ts::a fifth pick is refused with "Up to 4 people per message";
::chips clear when the message is accepted; ::chips stay with the draft when it is rejected)
Status: met

**AC-R202** WHEN a message with chips starts a task (`createRun`, `src/services/workspaces.ts:1677`,
body `{spec}` at `:1734`) THE SYSTEM SHALL send `mentions: [{userId}]` beside `spec`, in chip
order; a message without chips sends no `mentions` key.
Proves: a-member-tags-a-colleague-from-the-composer; Unproven (unit test:
src/services/workspaces.test.ts::createRun sends mentions beside spec only when there are tags)
Contract: POST /v1/runs `CreateRunRequest.mentions`
Status: met

**AC-R203** WHEN a message with chips goes to a thread whose task is live (today queued or steered
through `POST /v1/runs/{urn}/messages`, `WorkspaceChatContext.tsx:997`, `:1209`, whose
`SendRunMessageRequest` has no `mentions`) THE SYSTEM SHALL send it as `POST /v1/runs` with the
thread's `spaceId` and `threadId`, `spec.inboxMode` `QUEUE` or `STEER` as chosen, and `mentions`,
and read the receipt from `inbox` (Q1). Untagged messages keep today's path. The app handles the
live-task answers of `POST /v1/runs` with its existing error mapping: 202 with `inbox`, 409
(retryable), 429 `inbox_full`, and the run-creation rate limit; no new error copy.
Proves: a-tag-sent-to-a-busy-task-rides-on-the-message
Contract: POST /v1/runs `spec.inboxMode`, `mentions`; `CreateRunResponse.inbox`; 202, 409, 429 `inbox_full`
Status: met

**AC-R204** WHEN `POST /v1/runs` answers 400 with `mention_invalid:` THE SYSTEM SHALL show the text
after the prefix by the composer, put the draft text and chips back, and add no user bubble.
Proves: a-refused-tag-keeps-the-draft
Contract: POST /v1/runs, 400 `mention_invalid:`
Status: met

**AC-R205** WHEN the thread messages read carries `mentions [person]` on a person's message THE
SYSTEM SHALL show each tagged person as a small chip under that bubble (name; username in the
tooltip).
Proves: a-member-tags-a-colleague-from-the-composer; Unproven (unit test:
src/components/dashboard/MentionChips.test.tsx::the chip shows the name and the username in its tooltip)
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages `records[].mentions`
Status: met

### The asker's thread

**AC-R206** WHEN an `outbox.card` with `jig: "vam.request"` and `source: "host"` arrives live or in a
finished run's events (`cardFrom`, `src/utils/outbox.ts:64`; `hostCardEvents`,
`src/utils/chatInbox.ts:215`) THE SYSTEM SHALL check its data against the vendored
`src/jig/spec/builtins/request.json` (copied from VAM, registered in `src/jig/registry.ts:93`,
digest re-pinned in `src/jig/specDigest.ts:28`) and draw it keyed by `card_id`, updated in place;
a `show` tool call or a non-host event naming it, or data that fails the check, paints nothing,
as for `vam.delegation`. For `vam.request` (as AC-R38) the card has no action and its result is
empty: it offers no button, form or tool call, and a click on it sends nothing.
Proves: the-asker-sees-the-request-card-follow-the-reply; Unproven (unit test:
src/utils/outbox.test.ts::a vam.request card paints only from the host and only when its data checks)
Contract: `spec/jig/builtins/request.json` (AC-R38, AC-R55)
Status: met

**AC-R207** WHEN a `vam.request` card is drawn THE SYSTEM SHALL show the person's name with
`@username` beside it, the excerpt as plain text, a heading "You asked {name}" (`sent`) or
"{name} asked you" (`received`), and the state as "Waiting for a reply" (`open`), "Replied",
"Declined", "Expired: no answer in 14 days" or "Could not be delivered"; the asker's card has no
link (it carries no recipient ids).
Proves: the-asker-sees-the-request-card-follow-the-reply; Unproven (unit test:
src/utils/requestCard.test.ts::labels each of the five states and both directions)
Status: met

**AC-R208** WHEN the thread's messages hold a `task_start` whose `detail.source` is
`{kind: request, requestId, outcome}` THE SYSTEM SHALL show the `vam.request` card whose `card_id`
is that `requestId` in that outcome (finished runs' events are read once,
`WorkspaceChatContext.tsx:730-745`, so the end update on the ended asking run is not seen live; Q7).
Proves: the-asker-sees-the-request-card-follow-the-reply
Contract: thread messages `task_start` `detail.source` kind `request` (AC-R54)
Status: met

**AC-R209** WHEN a user message carries `author {kind: person, …}` THE SYSTEM SHALL draw it as a
"From {name}" bubble in the `your_agent` style (`src/components/dashboard/DashboardChatView.tsx:1048-1076`; widen
`readMessageAuthor`, `src/services/workspaces.ts:2227`, and `MessageAuthor`,
`src/types/vam.ts:1648`, at e87b063), the username as a second line, and the body with the opening
`<vam:reply …>` line and the closing `</vam:reply>` removed, the rest as plain text (Q3). Other
author kinds read as today.
Proves: the-asker-sees-the-request-card-follow-the-reply; Unproven (unit test:
src/utils/requestFence.test.ts::strips the reply tags and the request block and leaves forged inner tags as text)
Contract: `MessageAuthor` kind `person` (AC-R54); the reply fence (AC-R53)
Status: met

### The colleague's request thread

**AC-R210** WHEN a thread read has `origin.kind: "request"` THE SYSTEM SHALL keep `fromUser` and
`request` (`parseThreadRead`, `src/services/workspaces.ts:1180`; `ThreadOrigin` `:1156`), show a
"Request from {name}" badge with the username in its tooltip beside today's badge
(`ThreadOriginBadge`, `src/components/chat/ThreadOrigin.tsx:26`; shown at `ChatPage.tsx:459`), and
at the top of the thread, run or no run, the `vam.request` card drawn from `request` (direction
`received`, excerpt its first 140 characters, its `state`) with the whole `request.message`
beneath it as plain text, labelled "Written by {name}'s assistant and approved by {name}" (Q4).
Proves: a-colleague-opens-a-request-from-her-notifications; Unproven (unit test:
src/services/workspaces.test.ts::parseThreadRead keeps fromUser and request and never asker ids)
Contract: thread detail `origin.fromUser`, `request` (AC-R35, AC-R54)
Status: met

**AC-R211** WHEN her first message in a request thread is read back starting with the
`<vam:request …>`…`</vam:request>` block THE SYSTEM SHALL show only the text after the block in
her bubble.
Proves: a-colleague-opens-a-request-from-her-notifications
Contract: the request fence (AC-R36)
Status: met

### Notifications

**AC-R212** WHEN the drawer lists `request.received`, `request.replied` or `request.declined` THE
SYSTEM SHALL show the served title as plain text with its kind label ("Request", "Reply",
"Declined"; `kindMeta`, `src/components/notifications/notificationView.ts:35`). A click on
`request.received` opens its thread and never calls `/acted`: the edit adds `request.received` to
`DECISION_KINDS` (`src/types/vamNotifications.ts:62`, at e87b063), so `isDecisionKind` is true and
`shouldMarkActed` (`:272`) is false; the thread opens at once. A click on `request.replied` or `request.declined`
opens the detail in the drawer with `agentText` whole under its label (`agentBlock`, `:259`) and
"Open the thread" (Q5). The thread target is read from the record's existing target fields `spaceId` and
`threadId` (`NotificationRecord`, `vamNotifications.ts:23-24`; `cardPlan` builds the thread plan
from them; the server record also names the agent by `agentUrn`, which the app type does not read,
and `action.target {kind, id}`; notifications.md, "Where it happened"). AC1 and AC2 name no other
fields, so none are added. With no agent named on the record, a thread opens on the agent-less route
`/workspaces/{spaceId}/threads/{threadId}` (`src/routes/AppRoutes.tsx:165`), never under the
agent on screen (`AppLayout.tsx:1242-1322`).
Proves: a-colleague-opens-a-request-from-her-notifications, replies-and-declines-show-in-notifications;
the-notification-opens-on-no-agent-route; Unproven (unit tests:
src/types/vamNotifications.test.ts::request.received is never marked acted;
::request.replied and request.declined are not decision kinds;
src/components/notifications/NotificationsPanel.test.tsx::a request.received thread opens at the agent-less route even when another agent is on screen)
Contract: GET /v1/notifications, GET /v1/notifications/{id} `agentText` (AC-R37, AC-R49)
Status: met

### Staying inside the frozen JSON

**AC-R213** WHEN AC3b ships THE SYSTEM SHALL call only the vamd routes the app already calls plus
`GET /v1/people`, and `e2e/ask-colleague.spec.ts` SHALL be listed in `E2E_SPECS`.
Proves: every scenario in e2e/ask-colleague.spec.ts (its mock answers 404 to any other path and the
test fails if one is called); Unproven (check at /build: `grep e2e/ask-colleague.spec.ts` in the `E2E_SPECS` block of
`.github/workflows/pr-tests.yml`, lines 26-30)
Contract: VAM docs/api/openapi.yaml after AC1 and AC2
Status: met

## Scenarios to add (pending)

All in `e2e/ask-colleague.spec.ts`, Desktop Web project, vamd mocked by `askColleagueMock.ts`.
JSON shapes are copied from the AC1 and AC2 specs, not invented.

- `a-member-tags-a-colleague-from-the-composer`: given people `navya` ("Navya Rao", has an
  assistant) and `nadia` (none); when the asker types "@na"; then the list shows "Navya Rao" over
  `navya` and `nadia` greyed with "can't receive requests yet" and not pickable; when they pick
  Navya, finish the message and send; then the text reads "@Navya Rao …", a chip shows, the
  `POST /v1/runs` body has `mentions: [{userId}]` beside `spec`, and the read-back bubble shows a
  "Navya Rao" chip; an untagged message sends no `mentions`.
- `the-picker-explains-itself`: given the people route answering 429, then an empty list, then 500,
  then six people; when the asker types "@na" each time; then the list reads "Too many searches.
  Wait a moment.", "No one found", "Could not search people.", and five rows; Escape closes the
  list and Enter on an open list sends nothing; a fifth pick is refused with "Up to 4 people per
  message".
- `the-notification-opens-on-no-agent-route`: given another agent's thread on screen and a
  `request.received` with `spaceId` and `threadId`; when she clicks it; then the app is on
  `/workspaces/{sp}/threads/{th}`, not under the agent on screen.
- `a-tag-sent-to-a-busy-task-rides-on-the-message`: given a live task in the thread; when the asker
  queues a tagged message; then it goes as `POST /v1/runs` with the thread's ids,
  `spec.inboxMode: QUEUE` and `mentions`, and no `/v1/runs/{urn}/messages` call is made.
- `a-refused-tag-keeps-the-draft`: given `POST /v1/runs` answering 400
  `mention_invalid: that person is deactivated`; when the asker sends a tagged message; then
  "that person is deactivated" shows, the text and chip are back, and no new bubble is drawn.
- `the-asker-sees-the-request-card-follow-the-reply`: given a finished asking run whose events hold
  a host `vam.request` card `open` (and a `show` call naming `vam.request`, which paints nothing);
  then the card reads "You asked Navya Rao", `@navya` and "Waiting for a reply"; given then a report
  run whose `task_start` source is `{kind: request, outcome: replied}` and whose user message has
  `author.kind: person` and a `<vam:reply …>` body; then the card reads "Replied", and a "From Navya
  Rao" bubble shows the reply with "Approved by Navya Rao, not checked by VAM:" and no `<vam:`
  text.
- `a-colleague-opens-a-request-from-her-notifications`: given the recipient with a
  `request.received` "Request from Roshan" and a run-less request thread; when she opens the drawer
  and clicks it; then the row reads "Request", no `/acted` call is made, the app is on
  `/workspaces/{sp}/threads/{th}`, the thread shows the "Request from Roshan" badge and the card
  "Roshan asked you" with the whole message; given then her first task, the read-back bubble shows
  only her own text.
- `replies-and-declines-show-in-notifications`: given the asker with a `request.replied` whose detail
  attaches a 6 KiB reply and a `request.declined` "Your request to Navya Rao expired"; when they open
  each; then the labels read "Reply" and "Declined", the reply shows whole under "Approved by Navya
  Rao, not checked by VAM", and "Open the thread" opens the asker's thread.

Existing tests that must stay green: `e2e/my-assistant.spec.ts`, `e2e/agent-access.spec.ts`,
`e2e/apps.spec.ts`, `e2e/display-names.spec.ts`, `src/utils/threadLog.test.ts`,
`src/components/notifications/NotificationsPanel.test.tsx`,
`src/components/notifications/notificationView.test.ts`, `src/jig/check.test.ts`,
`src/jig/specDigest.test.ts` (re-pinned), and all of `yarn test`.

## Decisions

Q1 to Q9 below: the recommended answers are the decisions, Approved by the coordinator for Roshan under his fast-track, 2026-12-07 (to be
recorded as approved by the coordinator for Roshan under his fast-track, with the date, once
given). Requirements that depend on one say so.

1. **Tags on a message to a live task (AC-R203).** The app queues and steers through
   `POST /v1/runs/{urn}/messages`, which AC1 gives no `mentions`. Recommended: send tagged
   messages through `POST /v1/runs` with `spec.inboxMode`, which AC1 already covers (AC-R22,
   AC-R24); no contract change. Adding `mentions` to `SendRunMessageRequest` instead is a VAM
   contract change: **owner decision needed** if wanted.
2. **Can a greyed person be picked (AC-R200)?** Recommended: no. vamd would refuse `ask_person`
   with `recipient_no_assistant` anyway, and the design greys them.
3. **Fences in bubbles (AC-R209, AC-R211).** Recommended: remove the tags, keep the labels as
   plain text, hide the request block in her bubble (the card shows it). App-only; no new field.
4. **The whole request on the recipient's side (AC-R210).** The design's card holds a 140-character
   excerpt, but before her first task the thread has nothing else to read. Recommended: the card
   plus the whole message beneath it, labelled as the fence is.
5. **Reply and decline clicks (AC-R212).** Recommended: open the detail in the drawer, so the reply
   or reason (`agentText`) shows even when the asker's thread is gone; `request.received` opens the
   thread at once, as the design says.
6. **The card's data keys (AC-R206).** AC-R38 lists the card's contents but not its keys, and
   `request.json` is not on the lane yet. Recommended: W0 writes the scenarios with `label`,
   `username`, `excerpt`, `state`, `direction`, `requestId`, `card_id`; the card wave vendors the
   merged file; a differing key is a class A row here.
7. **How the card follows the end (AC-R208).** Recommended: from the report's `task_start` source,
   which the messages read already carries; no new event read or poll. A reload also reads the
   asking run's last card.
8. **Chips and text (AC-R201).** Recommended: the chips are the tags; deleting the "@Name" text
   leaves the tag until its chip is removed.
9. **Release order.** On a vamd without AC1 the people list answers 404, so no chip can be made and
   no `mentions` is sent. Recommended: the Squrell-App release PR opens after VAM's ask-colleague
   release reaches `main`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | AC-R213 | A | orchestrator | Squrell-App #71 | Thread `request.createdAt`/`endedAt` arrive as unix seconds; the app parses numbers (endedAt was dropped before). |
| 2026-12-07 | AC-R201 | A | coordinator for Roshan | Squrell-App #71 | The asker's bubble hides the trailing `[vam: mentioned … user id …]` host lines vamd appends for the model (display only). |
