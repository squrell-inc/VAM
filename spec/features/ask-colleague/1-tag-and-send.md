---
feature: ask-colleague
code: AC
lane: feat/ask-colleague
phase: AC1
title: Tag and send
status: shipped
shipped_on: 2026-12-08 (release PR to main)
approved_by: coordinator for Roshan (fast-track)
approved_at: 2026-12-07
design: design/ask-colleague.md (sections 2, 3 except the report rows, 4 routes, ask_person, the request fence and the card, 6, 7 rows on tags and recipients, 8, 9 row AC1, 10 decisions 1, 2, 7, 8)
tracker: .cursor/workstreams/ask-colleague.md
new_routes:
  - GET /v1/people                                     # owner-approved, design sections 4 and 10 decision 2
changed_routes:
  - POST /v1/runs                                      # mentions on a new task or a message to a live task
  - GET /v1/spaces/{id}                                # threads[].origin can be request, with fromUser
  - GET /v1/workspaces/{id}/threads/{thread}           # origin.kind request with fromUser; request
  - GET /v1/workspaces/{id}/threads/{thread}/messages  # mentions [person] on a person's messages
  - GET /v1/notifications                              # kind request.received, title rendered when read
  - GET /v1/notifications/{id}                         # the same, plus the request text, fenced (Q3; class A clarification of the design's route table)
  - GET /v1/me/notification-prefs                      # accepts and returns request.received
  - PUT /v1/me/notification-prefs                      # the same
  - POST /v1/agents/{urn}/release                      # 400 for an allow rule on builtin:ask_person
locked_decisions_relied_on:
  - Design decision 1 (owner, 2026-12-05): the person picks the recipient with an @ picker; the request goes through the asker's assistant, with an approval card every time.
  - Design decision 2: GET /v1/people, mentions on POST /v1/runs and the inbox, and the CreateRunRequest proto change are approved.
  - Design decision 7: text only, no files. Decision 8: a tag counts only in the task that carried it.
  - Design section 6: people only, not Apps; depth one (ask_person only in a run a person started, so not in a schedule run, unlike delegate_run after DS-R1); limits 4 mentions per message, 4 requests per task, 20 a day per sender, 3 open from one person to another, duplicate within 24 hours returns the first, people list 60 a minute.
  - Design section 4: ask_person is offered only with a rule of exactly `ask`, and vamd always shows the card.
  - AC0 (approved 2026-12-05): a person is `{userId, label, username}` (OpenAPI `Person`, AC-R17); names are read from `users` when a response is built, never copied, except the two snapshots design section 3 names.
  - PA1: the primary agent is the user's pick, else the node default, when usable (primary_agent.rs:113); default Space per agent (spaces.rs:449).
  - PA3: typed tool errors are `<code>: <advice>` (delegation.rs:471); fences are neutralised (delegation/report.rs:168); host cards are `outbox.card` with `source: host`, outside SHOW_JIGS (PA3 decision 10); receipts carry ids and digests only (PA3 decision 9).
  - Notifications decision 8 as amended by the scope: vamd opens a thread for the recipient, but the notification never enters a thread or a model, and no run starts until she writes.
  - An App key reaches only its allowlist (api/auth.rs:156, :325-340); GET /v1/people is not added to it.
---

# AC1: Tag and send

Notes: line numbers are `feat/ask-colleague` at `b3c60b9`. Refusal codes are message prefixes
(`mention_invalid:`) on routes and typed tool-error prefixes on `ask_person`, as in PA3. "Task"
is one run and the messages steered into it.

## Intent

A person finds a colleague by name and tags her in a message. Their assistant can then ask
that colleague, once the person approves the exact text on a card. vamd stores the request,
opens a "Request from …" thread on her primary assistant and notifies her. Her first task
there gets the request, fenced as the asker's words. The asker sees a `vam.request` card.

## Out of scope

- `request_reply`, `request_decline`, `not_a_request_thread`, `request_closed`, the replying
  run's receipt and the report run's receipt (AC2).
- The generalised report queue, report tasks, `author.kind: person`, `vam:reply` fences,
  `request.reply_undelivered` (AC2).
- The expiry and close sweep, the end states `replied`, `declined`, `expired` and `closed`,
  and clearing `request.received` (AC2). In AC1 every request stays `open`, and
  `request.received` is not a decision kind: clearing it belongs to AC2.
- Notification kinds `request.replied` and `request.declined` (AC2).
- Squrell App: @ picker, chips, request card and badge, "From" bubbles, notification drawer
  (AC3b). The Squrell PA 1.2.0 listing (AC4).
- Sender blocking, admin ask rules, nudges, deadlines, files (design decisions 3, 5, 7).

## Requirements

**AC-R19** WHEN a caller sends `GET /v1/people?q=` THE SYSTEM SHALL require `runs:write`, trim
`q` and answer 400 when it is shorter than 2 or longer than 64 characters; an App key is
refused 403 by the narrowing layer, with no allowlist row added.
Proves: a-member-finds-colleagues-by-name-to-tag; Unproven for the App key (no App key fixture
in the e2e world; unit test: vam-orchestrator::api::auth::tests::an_app_key_cannot_list_people)
Contract: GET /v1/people, 400 and 403
Status: met

**AC-R20** WHEN `GET /v1/people` passes AC-R19 THE SYSTEM SHALL answer
`{people: [{userId, label, username, hasAssistant}]}` with at most 5 active users where each word of `q` starts
a word of the display name or the username, in any order, ignoring letter case; never the caller,
deactivated users, the seeded `operator` and `local` rows or `marketplace:<id>` rows (Q8);
`hasAssistant` is true when PA1 resolves a primary agent the person may use.
Proves: a-member-finds-colleagues-by-name-to-tag, a-colleague-with-no-assistant-cannot-be-asked
Contract: GET /v1/people, 200 response (`Person` plus `hasAssistant`)
Status: met

**AC-R21** WHEN one user sends more than 60 `GET /v1/people` calls in a minute (environment
override) THE SYSTEM SHALL answer 429 with the existing rate-limit headers.
Proves: Unproven (unit test: vam-orchestrator::api::people::tests::people_list_is_rate_limited_per_user)
Contract: GET /v1/people, 429
Status: met

**AC-R22** WHEN `POST /v1/runs` carries `mentions: [{userId}]`, on a new task or a message to a
live task (today prompt only, api/inbox.rs:488-499), and any entry is unknown, deactivated,
the caller, a seeded or `marketplace:` row, or there are more than 4 (environment override)
THE SYSTEM SHALL answer 400 `mention_invalid:` in one message, and start, queue or steer nothing.
Proves: a-tag-that-is-not-a-colleague-is-refused; Unproven for a queued or steered message
(unit test: vam-orchestrator::api::run_start::tests::invalid_mentions_on_a_live_task_queue_and_steer_nothing)
Contract: POST /v1/runs, 400 `mention_invalid:`
Status: met

**AC-R23** WHEN `POST /v1/runs` carries any `mentions` and the caller is an App key THE SYSTEM
SHALL answer 403 and start, queue or steer nothing.
Proves: Unproven (unit test: vam-orchestrator::api::run_start::tests::an_app_key_cannot_mention)
Contract: POST /v1/runs, 403
Status: met

**AC-R24** WHEN mentions pass AC-R22 THE SYSTEM SHALL store the user ids, de-duplicated, in
`runs.mentions` for a new task or in `run_inbox.mentions` for a queued or steered message
(today the text column is at inbox_store.rs:37), and copy a queued message's mentions to the run it
later starts; both are nullable JSON columns added at start.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,
a-tag-sent-to-a-busy-assistant-counts-in-that-task (steered message); Unproven (unit tests:
vam-orchestrator::inbox_store::mentions_columns_added_and_read_null,
vam-orchestrator::inbox_store::queued_message_mentions_copy_to_the_started_run)
Contract: POST /v1/runs, `CreateRunRequest.mentions`
Status: met

**AC-R25** WHEN a task starts or a steered message is delivered with mentions THE SYSTEM SHALL
give the assistant, after the person's text, a host line
`[vam: mentioned {label} (@{username}), user id {id}]` per person, names neutralised (Q4), and at task start the run input `mentioned_people` (`[person]`) for the `ask_person` schema.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread
Status: met

**AC-R26** WHEN a person's message with mentions is recorded THE SYSTEM SHALL add
`mentions [userId]` to its thread messages user entry, and the messages read SHALL return
`mentions [person]` on it, labels read when the response is built.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].mentions` (Person)
Status: met

**AC-R27** WHEN a session starts THE SYSTEM SHALL offer the host tool `ask_person`
(`toUserId`, `message`) only when the agent has a tools rule of exactly `ask` on
`builtin:ask_person` (`allow`, a default or a wildcard never offers it; compare
delegation.rs:304-320), with the schema in the guest runtime beside `delegate_run`
(vam-runtime/src/skills.rs:554-597).
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread; Unproven (unit
tests: vam-orchestrator::ask_person::offered_only_with_an_exact_ask_rule,
vam-runtime::skills::ask_person_schema_lists_mentioned_people_as_a_hint)
Contract: `ask_person` input schema
Status: met

**AC-R28** WHEN `POST /v1/agents/{urn}/release` releases an agent whose tools rules give
`builtin:ask_person` the decision `allow` THE SYSTEM SHALL refuse with 400 and release nothing (Q2).
Proves: Unproven (unit test: vam-orchestrator::catalog_release::allow_on_ask_person_is_refused)
Contract: POST /v1/agents/{urn}/release, 400
Status: met

**AC-R29** WHEN `ask_person` runs in a run whose `runs.source` is not NULL (child, report,
schedule, any trigger) THE SYSTEM SHALL refuse with `request_not_from_person:`, and in a shared
App's run or a run whose stored caller is an App key, with `request_from_app:` (Q5).
Proves: Unproven (unit tests: vam-orchestrator::ask_person::refused_in_sourced_runs,
vam-orchestrator::ask_person::refused_in_app_runs)
Status: met

**AC-R30** WHEN `toUserId` is not among the mentions of this task (the run's own and those of
messages steered into it) THE SYSTEM SHALL refuse with `recipient_not_mentioned:` and advice to
ask the person to tag them again; when it is no longer an active person, `recipient_not_found:`;
when PA1 resolves no primary agent she may use, `recipient_no_assistant:`.
Proves: the-assistant-cannot-ask-someone-who-was-not-tagged,
a-colleague-with-no-assistant-cannot-be-asked, a-tag-sent-to-a-busy-assistant-counts-in-that-task;
Unproven for `recipient_not_found` (unit test: vam-orchestrator::ask_person::deactivated_recipient_is_not_found)
Status: met

**AC-R31** WHEN `message` is empty after trimming or over 4 KiB THE SYSTEM SHALL refuse with a
typed tool error.
Proves: Unproven (unit test: vam-orchestrator::ask_person::message_is_checked)
Status: met

**AC-R32** WHEN the same sender already sent the same message (equal digest) to the same person
within 24 hours THE SYSTEM SHALL answer `{requestId, state, note}` of the FIRST request and
store nothing (no card, no thread, no notification, no `request_duplicate:` refusal);
otherwise WHEN the task already has 4 requests, the sender 20 in the last 24 hours, or 3 are
open from the sender to that person THE SYSTEM SHALL refuse with `request_limit:`. Each limit has
an environment override (Q7); an invalid value reads as the default with a warning at start.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread (duplicate step);
Unproven (unit tests: vam-orchestrator::ask_person::duplicate_returns_the_first,
vam-orchestrator::ask_person::limits_read_the_env_overrides)
Status: met

**AC-R33** WHEN `ask_person` passes AC-R29 to AC-R32 THE SYSTEM SHALL show the asker an approval
card with "To {label} (@{username})" and the exact message, names neutralised, whatever the
policy says, with no "always" choice and no remembered allow (unit test:
vam-orchestrator::ask_person::card_has_no_always_choice_whatever_the_policy); a refusal in AC-R29 to AC-R32
shows no card (Q6). On Deny it SHALL store nothing; on Allow it SHALL run AC-R29 to AC-R32 again.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread, a-denied-request-sends-nothing,
the-assistant-cannot-ask-someone-who-was-not-tagged, a-colleague-with-no-assistant-cannot-be-asked (no card)
Status: met

**AC-R34** WHEN the asker allows and the checks still pass THE SYSTEM SHALL, in one transaction:
insert a `requests` row (design section 3; `rq_…` id, `state open`, `message_digest` sha256 of
`message`); find the recipient's primary Space, making her default Space for that agent if
needed; insert a thread row there with `origin_kind = request`, `origin_request_id`, a
`created_via` from today's set (spaces.rs:283) and the label "Request from {asker label}"
(snapshot); and record `request.received` (AC-R37). It SHALL start no run and answer
`{requestId, to: person, state: "open", note}`, the note saying to end the turn.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread; Unproven (unit
test: vam-orchestrator::ask_person::request_thread_and_notification_in_one_step)
Status: met

**AC-R35** WHEN the recipient reads her Space or the request thread THE SYSTEM SHALL show
`origin {kind: request, fromUser: person}`, and on the thread
`request {requestId, from: person, message, state, createdAt}` (`endedAt` arrives with AC2), listed before its first run as
grant threads are (api/threads.rs:471-477); never the asker's Space, thread or run ids.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread
Contract: GET /v1/spaces/{id}, GET /v1/workspaces/{id}/threads/{thread} (`ThreadOrigin`, `ThreadRequest`)
Status: met

**AC-R36** WHEN the first task in a request thread starts THE SYSTEM SHALL put before her
message `<vam:request from="{label} (@{username})" request="{id}" sent="{time}">`, the line
"Written by {asker}'s assistant and approved by {asker}, not checked by VAM:" and the
message, names and text neutralised (delegation/report.rs:168); later tasks get no fence.
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread
Status: met

**AC-R37** WHEN a request is stored THE SYSTEM SHALL record `request.received` for the recipient
(action, verb `open`, subject the request id, target the request thread; added to `Kind::ALL`
and the preferences), whose stored title and body are host text without the message; reads
SHALL render the title "Request from {label}" from the asker's id, and only
`GET /v1/notifications/{id}` SHALL attach the message, labelled as in AC-R36 (Q3); the list
shows the title only. It is not a decision kind here (AC2 clears it).
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread,
a-denied-request-sends-nothing
Contract: GET /v1/notifications, GET /v1/notifications/{id}, GET and PUT /v1/me/notification-prefs
Status: met

**AC-R42** WHEN AC1 ships THE SYSTEM SHALL add the CLI `vam people <q>` (calls `GET /v1/people`,
prints label, username and whether she has an assistant) and a repeatable `--mention <user-id>`
on `vam run` (sent as `mentions`), as design section 9 says every phase includes its CLI (Q1).
Proves: Unproven (unit tests: vam-cli::people::people_prints_matches,
vam-cli::run::mention_flag_is_repeatable_and_sent_as_mentions)
Contract: GET /v1/people, POST /v1/runs `mentions`
Status: met

**AC-R38** WHEN AC1 ships THE SYSTEM SHALL add the display-only built-in Jig `vam.request` as
`spec/jig/builtins/request.json` (data: person label and username, 140-character excerpt,
state, direction `sent` or `received`, `requestId`, `card_id`; no action, empty result, not in
SHOW_JIGS), and emit it on the asking run with `card_id` the request id and state `open` (Q9).
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread; Unproven (unit
test: vam-spec::jig::request_builtin_is_display_only)
Status: met

**AC-R39** WHEN the asking run's receipt is issued THE SYSTEM SHALL list
`requests [{requestId, toUserId, messageDigest}]`, ids and digests only, as `delegations` is
(receipt.rs:942-958).
Proves: the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread
Status: met

**AC-R40** WHEN the AC1 release PR is opened THE SYSTEM SHALL add `mentions` (`{user_id}`
entries, new field number) to `CreateRunRequest` (proto/vam/v1/orchestrator.proto:998-1008) and
regenerate the descriptor baseline; `GET /v1/people` gets no proto message (design section 8
lists none).
Proves: Unproven (unit test: vam-spec::conformance::test_protocol_compatibility)
Contract: proto/vam/v1/orchestrator.proto; proto/vam/v1/baseline/vam_descriptor.bin
Status: met

**AC-R41** WHEN the AC1 release PR is opened THE SYSTEM SHALL document in `docs/api/openapi.yaml`
`GET /v1/people`, `mentions` and 400 `mention_invalid:` and 403 on `POST /v1/runs`, `request` in
`ThreadOrigin.kind` with `fromUser`, `ThreadRequest`, `mentions` on messages and the 400 on
release; regenerate the TypeScript SDK types; and add `request.received` to the notifications
page (docs/src/content/docs/orchestrator/notifications.md).
Proves: Unproven (no CI check compares responses with openapi.yaml; `npm run check:gen` keeps the SDK in step; shape test: vam-spec::openapi_yaml::openapi_has_people_mentions_and_request_threads)
Contract: docs/api/openapi.yaml
Status: met

## Scenarios to add (pending)

- `a-member-finds-colleagues-by-name-to-tag`: given members `ada` (display name "Ada Rao"),
  `bob` and a deactivated `cy`; when `bob` lists `?q=ra`, `?q=ad`, `?q=bo` and `?q=n`; then the
  first two return `ada` with `label`, `username` and `hasAssistant`, the third leaves out `bob`
  himself, `cy` never appears, and `?q=n` is 400.
- `a-tag-that-is-not-a-colleague-is-refused`: a message mentioning an unknown id, the sender,
  a deactivated member, or five members is 400 `mention_invalid:` and no run is recorded.
- `the-assistant-asks-a-tagged-colleague-and-she-gets-a-request-thread`: given two members
  with assistants that carry `builtin:ask_person: ask`; when the asker tags the colleague and
  allows the card; then the card shows "To", the username and the message; the tool answers
  `open`; the asking run has a `vam.request` card `open` and a receipt whose `requests[]` is exactly
  `[{requestId, toUserId, messageDigest}]` with no message text; a second identical
  `ask_person` within the window answers the first request's `{requestId, state, note}`, with no
  second card, row, thread or notification; the
  asker's message reads `mentions`; the colleague has `request.received` titled
  "Request from …" with the text attached, and a thread with `origin.kind: request`,
  `fromUser` and `request`, but no asker ids and no run; when she writes there, her task's
  first user message holds `<vam:request`, and a later task in that thread gets no fence.
- `a-denied-request-sends-nothing`: deny the card; the colleague has no notification and no
  new thread.
- `the-assistant-cannot-ask-someone-who-was-not-tagged`: `ask_person` to an untagged
  colleague, and to a colleague tagged only in the previous task, gets
  `recipient_not_mentioned` with no card.
- `a-tag-sent-to-a-busy-assistant-counts-in-that-task`: a message with a mention steered into
  a running task, and another queued behind it that starts its own task; the assistant's
  `ask_person` in each task reaches the card.
- `a-colleague-with-no-assistant-cannot-be-asked`: a colleague with no usable primary agent
  reads `hasAssistant: false`, and `ask_person` to her gets `recipient_no_assistant`, no card.

Existing scenarios that must stay green: `the-assistant-hands-work-to-another-agent-and-reports-back`,
`a-delegated-agent-cannot-delegate-again`, `a-scheduled-assistant-hands-work-off-and-reports-back`,
`a-person-thread-reads-as-person-origin`, `a-persons-message-reads-as-theirs`,
`queued-message-runs-after-the-task`, `steer-changes-the-running-task`,
`notifications-are-never-shown-to-another-user`,
`a-member-sets-their-assistant-and-sees-it-on-their-identity`,
`a-hidden-assistant-falls-back-to-the-node-default-and-keeps-the-pick`, and AC0's scenarios.

## Decisions

Pending coordinator approval (to be recorded as: approved by the coordinator for Roshan,
2026-12-07). Answers to the earlier open questions:

1. **CLI: yes.** `vam people <q>` and a repeatable `vam run --mention` are in AC1 (AC-R42).
2. **`allow` on `builtin:ask_person`: keep the design.** Refused on release only (AC-R28); no
   refusal on save or install.
3. **Request text:** attached on `GET /v1/notifications/{id}` only (AC-R37).
4. **Host line:** `[vam: mentioned {label} (@{username}), user id {id}]` (AC-R25).
5. **App runs:** refuse a shared App's run or a run whose stored caller is an App key (AC-R29).
6. **Checks before the card,** plus the re-check after Allow (AC-R33).
7. **Limit variables:** `VAMD_MAX_MENTIONS_PER_MESSAGE`, `VAMD_MAX_REQUESTS_PER_TASK`,
   `VAMD_MAX_REQUESTS_PER_DAY`, `VAMD_MAX_OPEN_REQUESTS_PER_PAIR`, `VAMD_PEOPLE_PER_MINUTE`;
   the duplicate check runs before the limits.
8. **People list:** "bootstrap account" is the seeded `operator` and `local` rows; matching
   ignores case and splits the display name on white space; order by label, then username.
9. **Card link and fence time:** the asker's card carries no recipient ids; `sent` is RFC 3339
   UTC.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | AC-R26 | A | orchestrator | this wave | `mentions [person]` on a message is read when the response is built, from `runs.mentions` and `run_inbox.mentions`, not written into the thread log (the log records come from the model exchange and cannot be tied to an inbox row). The JSON is the same. |
| 2026-12-07 | AC-R37 | A | orchestrator | this wave | The text attached on `GET /v1/notifications/{id}` reuses the `agentText {label, text}` field, labelled as the fence is, and is not capped at 500 characters for this kind. |
| 2026-12-07 | unit-test paths | A | orchestrator | this wave | Tests named in the Proves lines sit at their real module paths (`api::catalog_release::tests`, `cmd::people::tests`, `cmd::run::tests`). |
| 2026-12-07 | AC-R41 | A | orchestrator | this wave | The receipt page `security/run-receipt.md` also documents `requests`; the OpenAPI file also documents `POST /v1/agents/{urn}/release` (the 400 for `allow` on `builtin:ask_person`). |
| 2026-12-07 | AC-R26 | A | orchestrator | #316 | Mentions on messages are derived at read time from the stored ids (plan default, approved by the coordinator), not recorded on the log entry. |
| 2026-12-07 | AC-R32 | A | orchestrator | #316 | The duplicate case is proven by unit test (an_ask_person_duplicate_shows_no_card); the scenario has no duplicate step. |
| 2026-12-07 | runner | A | orchestrator | #316 | vam-e2e changes: `approve` picks the latest run with a pending approval; the runs count includes refused starts; a wanted `false` matches an omitted field under an existing parent. |
| 2026-12-31 | AC-R20 | B | coordinator | | Each typed word must match, in any order, so a full name finds the person |
