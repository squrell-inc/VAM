---
feature: primary-agent
code: PA
lane: feat/primary-agent
phase: PA2
title: Thread tree fields
status: shipped
shipped_at: 2026-12-03  # release PR feat/primary-agent into main
verified_at: 2026-12-02  # waves #265, #266, #268, #270
approved_by: Roshan
approved_at: 2026-12-02
design: design/primary-agent.md (sections 3, 4, 7, 8)  # lands on the lane via VAM PR #261
tracker: .cursor/workstreams/primary-agent.md (made at /build)
new_routes: []
changed_routes:
  - GET /v1/spaces/{id}                                   # each thread adds origin
  - GET /v1/workspaces/{id}/threads/{thread}              # adds origin, children
  - GET /v1/workspaces/{id}/threads/{thread}/messages     # user-side messages add author
locked_decisions_relied_on:
  - Thread log v1 stays v1; task_start gains an additive `source` key (design section 7).
  - The origin field is `fromThreadId`, never `parentThread`; `parentThread` keeps meaning "the thread an upgrade continued" (design section 4).
  - Older threads read as `person`; threads with created_via = 'grant' read as `schedule`; no parent backfill (design section 3).
  - All new response fields are additive; no route is added or removed (design section 4).
  - Work outside chat decision 6, read as "any run a person did not start" (design section 7). In PA2 a run is person-started when its `runs.source` IS NULL (grants.rs:144); any non-NULL source is outside PA2's person rule (PA3 handles `delegate:` and `report:`).
---

# PA2: Thread tree fields

## Intent

Lay the thread tree fields from the design (`origin`, `children`, `author`, `task_start.source`)
and fill them for the threads that exist today: threads a person starts and threads a schedule
starts. PA3 then only adds writers for sub-agent threads and reports; PA4 can read the JSON.

## Out of scope

- Sub-agent threads, the `delegations` table, `delegate_run`, report tasks, the `vam.delegation`
  card and the `runs.source` writers `delegate:` and `report:`. All of these are PA3.
- Writing `origin.kind = sub_agent`. Storage and the schema accept it, but nothing in PA2 writes it.
  `origin_space_id`, `origin_thread_id`, `origin_run_id` and `started_by_agent_urn` are added but
  stay NULL in PA2, so `fromSpaceId`, `fromThreadId`, `fromRunId` and `startedBy` never appear.
- Filling `children`. Its entries (with `state` from `queued` to `not_started`) come from
  delegations, which arrive in PA3. In PA2, `children` is always present and always `[]`.
- `author.kind = your_agent`. It is only for report tasks (PA3). In PA2, every user-side message
  reads `you`. Part 2's `person` author kind and `request` origin kind are not added.
- `task_start.source` kinds `delegate` and `report` (PA3). PA2 does not touch
  `DELEGATE_RUN_SOURCE` (notifications.rs:25) or any other reserved source value.
- Backfilling `origin_*` columns on existing rows, or any parent links for old threads.
- Any field on routes the design does not name, such as `GET /v1/workspaces/{id}/threads`,
  the thread rename response, or the App Space reads (owner decision 6: added in PA4 only if the app needs them).
- App UI (badge, "Started from here", author labels). That is PA4.

## Requirements

**PA-R101** WHEN vamd starts on a database that does not yet have the new columns THE SYSTEM SHALL
add `origin_kind`, `origin_space_id`, `origin_thread_id`, `origin_run_id` and `started_by_agent_urn`
to `threads` as nullable TEXT columns, and leave every existing row unchanged.
Proves: Unproven (unit test: vam-orchestrator::spaces::thread_origin_columns_added_without_rewrite)
Status: met

**PA-R102** WHEN vamd writes or reads `origin_kind` THE SYSTEM SHALL check it in the Rust store
path, not with a database CHECK constraint (Part 2 adds `request`): a write takes only `person`,
`sub_agent` or `schedule`, and a stored value outside those reads by the PA-R105 fallback.
Proves: Unproven (unit test: vam-orchestrator::spaces::origin_kind_checked_in_the_store_path)
Status: met

**PA-R103** WHEN any path other than a grant creates a thread row (`created_via` `run` or `api`)
THE SYSTEM SHALL write `origin_kind = person` and leave the other four origin columns NULL. The
upgrade continuation thread follows PA-R115 instead.
Proves: a-person-thread-reads-as-person-origin
Status: met

**PA-R104** WHEN a schedule's grant issuance creates a new thread THE SYSTEM SHALL write
`origin_kind = schedule` on its row and leave the other four origin columns NULL.
Proves: a-scheduled-thread-reads-as-schedule-origin
Status: met

**PA-R105** WHEN a thread row has no `origin_kind` THE SYSTEM SHALL read its origin as `schedule`
if its `created_via` is `grant` and as `person` otherwise, without writing to the row.
Proves: Unproven (unit test: vam-orchestrator::spaces::legacy_thread_rows_read_origin_from_created_via)
Status: met

**PA-R106** WHEN the owner reads a Space THE SYSTEM SHALL add `origin` to each entry of `threads`,
as `{kind}` with `kind` from PA-R103 to PA-R105 and no `from*` or `startedBy` keys.
Proves: a-person-thread-reads-as-person-origin, a-scheduled-thread-reads-as-schedule-origin
Contract: GET /v1/spaces/{id}, 200 response, `threads[].origin` (ThreadOrigin)
Status: met

**PA-R107** WHEN the owner reads one thread THE SYSTEM SHALL add `origin` as in PA-R106, read a
thread that has no `threads` row (known only to the thread log) as `{kind: person}`, and return
`origin` and `children: []` also for a grant thread that has no log yet (`empty_loaded`).
Proves: a-person-thread-reads-as-person-origin, a-scheduled-thread-reads-as-schedule-origin
Contract: GET /v1/workspaces/{id}/threads/{thread}, 200 response, `origin` (ThreadOrigin)
Status: met

**PA-R108** WHEN the owner reads one thread THE SYSTEM SHALL add `children` as an array, which is
empty for every thread in PA2.
Proves: a-person-thread-reads-as-person-origin, a-scheduled-thread-reads-as-schedule-origin
Contract: GET /v1/workspaces/{id}/threads/{thread}, 200 response, `children` (ThreadChild[])
Status: met

**PA-R109** WHEN a task starts or resumes in a run whose `runs.source` IS NULL THE SYSTEM SHALL
write `source: {kind: person}` in that `task_start` body. The source reaches the recorder from
the run row at all three `record_task_start` call sites (api/mod.rs:3146, api/resume_run.rs:484,
api/mod.rs:4735).
Proves: a-person-task-start-names-the-person-source
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].detail.source` on `task_start`
Status: met

**PA-R110** WHEN a task starts or resumes in a run whose `runs.source` is `broker:vam.schedule`
THE SYSTEM SHALL write `source: {kind: schedule, grantId}` in that `task_start` body, with
`grantId` the grant the run was started with (the run's trigger facts), and WHEN `runs.source`
is any other non-NULL value THE SYSTEM SHALL write no `source` key.
Proves: a-scheduled-task-start-names-the-schedule-source
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].detail` on `task_start`
Status: met

**PA-R111** WHEN a thread log holds `task_start` records written before PA2 (no `source`) next to
records written after it THE SYSTEM SHALL keep the log at version 1, serve both kinds of record
as they were written, and report `integrity: ok`.
Proves: thread-history-lists-tool-results (existing, stays green); Unproven (unit test:
vam-storage::thread_log::task_start_with_and_without_source_reads_as_v1)
Status: met

**PA-R112** WHEN the owner reads a thread's messages THE SYSTEM SHALL add `author: {kind: you, label: "You"}`
to each `message` record on the `main` lane whose role is `user` (in both views) and to each legacy
user turn, and to no other record. Roles are the chat wire strings (`system`, `user`, `assistant`,
`tool`); a tool result is always role `tool` (`LogMessage::from_wire`), never `user`. The
compaction summary (role `user`, on a `compaction` record, or in `view=context` the message that
starts with the summary header) and summary-lane instructions get no `author`. The user message
of a scheduled run also reads `you`, because the person approved that exact message.
Proves: a-persons-message-reads-as-theirs, a-scheduled-thread-reads-as-schedule-origin
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages, `records[].author` (MessageAuthor)
Status: met

**PA-R113** WHEN any of the three changed routes is read THE SYSTEM SHALL keep each existing
field with its name and meaning on the routes where it exists today: `freshStart`, `continuedBy`
and the row's `parentThread` on the Space read (api/spaces.rs:129-131), and `parentThread` from
the log meta on the thread read.
Proves: thread-that-used-a-removed-tool-continues-in-a-new-thread, thread-is-reached-by-its-id,
space-and-thread-can-be-renamed-in-place (all existing, stay green)
Contract: GET /v1/spaces/{id}; GET /v1/workspaces/{id}/threads/{thread}; .../messages
Status: met

**PA-R114** WHEN PA2 ships THE SYSTEM SHALL document `origin`, `children` and `author` on the three
changed routes in `docs/api/openapi.yaml`, as components `ThreadOrigin`, `ThreadChild` and
`MessageAuthor` with the design section 4 shapes and enums (including `sub_agent` and `your_agent`),
and the `task_start` `source` kinds `person` and `schedule`.
Proves: Unproven (no CI check compares responses with openapi.yaml; `npm run check:gen` in
rust.yml only keeps the TypeScript SDK types in step with the file, so they are regenerated)
Contract: docs/api/openapi.yaml, the three changed routes
Status: met

**PA-R115** WHEN a thread is continued in a new thread after an upgrade (`continue_thread_fresh`)
THE SYSTEM SHALL copy the five `origin_*` columns of the thread it continues onto the new row, or
the PA-R105 reading of that thread when its columns are NULL.
Proves: a-continued-thread-keeps-its-origin
Status: met

## Scenarios to add (pending)

- `a-person-thread-reads-as-person-origin`: given a member and an agent; when the member chats
  in a new thread; then the Space read shows that thread with `origin.kind: person` and no
  `fromThreadId`, and the thread read shows `origin.kind: person` and `children: []`.
- `a-scheduled-thread-reads-as-schedule-origin`: given a member with an approved schedule that
  runs in a new thread; when the thread is read before the run fires and again after; then both
  reads show `origin.kind: schedule` and `children: []`, the Space read shows the same origin,
  and the scheduled message reads `author.kind: you`.
- `a-person-task-start-names-the-person-source`: given a member and an agent whose tool asks
  first; when the member chats, approves, and the task resumes; then every `task_start` record
  in the thread has `detail.source.kind: person`.
- `a-scheduled-task-start-names-the-schedule-source`: given an approved schedule; when it fires;
  then the scheduled run's `task_start` record has `detail.source.kind: schedule` and a `grantId`.
- `a-continued-thread-keeps-its-origin`: given a scheduled thread whose agent drops a tool it
  used; when the thread is continued in a new thread; then the new thread reads
  `origin.kind: schedule`.
- `a-persons-message-reads-as-theirs`: given a member and an agent; when the member sends two
  messages; then both user records carry `author.kind: you` and a label, and the assistant
  and tool records carry no `author`.

## Owner decisions (Roshan, 2026-12-02)

1. A schedule-started `task_start` writes `source: {kind: schedule, grantId}` (PA-R110). This adds
   one `source` kind to design section 3.
2. The user message of a scheduled run reads `author.kind: you` (PA-R112).
3. `author.label` for `you` is the fixed text `You` (PA-R112).
4. An upgrade continuation thread copies the origin of the thread it continues (PA-R115).
5. The rule `created_via = 'grant'` reads as `schedule` covers every grant-made thread in Part 1.
6. Other routes that list threads get no `origin` in PA2; PA4 adds it only if the app needs it.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-02 | PA-R110 | B | Roshan | #262 | Adds `task_start.source` kind `schedule` with `grantId`, not in design section 3 (decision 1). |
| 2026-12-02 | PA-R115 | B | Roshan | #262 | Upgrade continuation copies origin (decision 4). |
| 2026-12-02 | PA-R112 | A | Roshan | #262 | Label text `You`; scheduled message reads `you` (decisions 2, 3). |
