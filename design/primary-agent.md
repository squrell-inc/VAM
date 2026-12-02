# Primary agent, Part 1: My assistant

Status: **approved by the owner 2026-12-02.** Read against `main` at `9e3d867`
(Squrell-App `530c0d4`). Lane branch: `feat/primary-agent`. Part 2 (Ask a colleague)
gets its own design. Background agents are a separate lane (`feat/background-agents`)
and are not covered here.

This replaces the 2026-11-01 proposal (`git show 11df310^:design/primary-agent.md`).
It keeps that proposal's report back, depth one, fan-out limit and three-link receipt,
and moves delegation from a `vam.delegate` broker to a vamd built-in, as the scope
approved.

## 1. What it solves

Today a person picks an agent for every job and is the router between them. After
Part 1, each person talks to one assistant. It runs their **own** other agents for
them, the result comes back into the same thread, and every hand-off is visible and
on a receipt. No one gets access to another person's agents or data.

## 2. How it works

```mermaid
flowchart TD
  O["Person opens the app"] --> P{"GET /v1/me: primaryAgent"}
  P -->|"own pick"| PS["Assistant opens in its Space"]
  P -->|"none set, or pick is gone"| ND["Node default agent, in its default Space for the person"]
  ND --> PS
  PS --> M["Person: get the Cornerstone agent to pull last week's completions"]
  M --> T["Assistant calls delegate_run: agent, title, message"]
  T --> A{"Existing approval card: agent, title, exact message"}
  A -->|"Deny"| X["Assistant is told no; nothing starts"]
  A -->|"Allow"| G{"vamd checks: person started this run, not itself, agent usable, under the per-task limit"}
  G -->|"refused"| E["Typed error to the assistant"]
  G -->|"ok"| C["Child run as the same person, in the target agent's default Space, new thread, origin sub_agent"]
  C --> W["Child works under its own rules; its asks go to the person in its thread"]
  W --> R["Child ends; receipt issued"]
  R --> Q["vamd queues a report task on the parent thread, author = child agent"]
  Q --> S["Assistant wakes on the report and explains it"]
```

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant V as vamd
  participant P as Assistant run (VM)
  participant C as Child run (VM)
  App->>V: POST /v1/runs (message to the assistant)
  V->>P: start task (source: person)
  P->>V: host tool delegate_run {agentUrn, title, message}
  V-->>App: approval needed (existing card)
  App->>V: decide: allow once
  V->>V: checks, child thread row (origin), delegations row
  V->>C: start run as the person (source: delegate)
  V-->>P: {childRunId, threadId, state: started}
  P-->>V: task ends
  C-->>V: task ends, receipt issued
  V->>V: queue report task on parent thread (source: report)
  V->>P: start report task
  P-->>App: reply; report shown as "From <child agent>"
```

```mermaid
stateDiagram-v2
  [*] --> asked: approval card shown
  asked --> refused: denied or check failed
  asked --> queued: target Space busy
  asked --> running: started
  queued --> running: Space frees up
  queued --> not_started: 24 h passed, Space deleted, or access removed
  running --> waiting: child waits on the person
  waiting --> running: person decides
  running --> done: succeeded
  running --> failed: failed or stopped
  done --> reported
  failed --> reported
  not_started --> reported
  refused --> [*]
  reported --> [*]
```

Every end state except `refused` produces exactly one report in the parent thread.

## 3. Data

| Where | New field | Type | Written by |
|---|---|---|---|
| `users` | `primary_agent_urn` | TEXT NULL (NULL = node default) | `PUT /v1/me/primary-agent` |
| `users` | `primary_space_id` | TEXT NULL (NULL = that agent's default Space) | same route |
| `node_operator_settings` | `default_primary_agent_urn` | TEXT NULL | `PUT /v1/node/primary-agent` (operator) |
| `threads` | `origin_kind` | TEXT `person` \| `sub_agent` \| `schedule` (Part 2 adds `request`) | vamd, when the row is made |
| `threads` | `origin_space_id`, `origin_thread_id`, `origin_run_id` | TEXT NULL | vamd, sub-agent threads only |
| `threads` | `started_by_agent_urn` | TEXT NULL | vamd, sub-agent threads only |
| `delegations` (new) | `child_run_id` (key), `parent_run_id`, `parent_space_id`, `parent_thread_id`, `owner_user_id`, `agent_urn`, `request_digest`, `state`, `reported_at`, `created_at` | TEXT / INTEGER | vamd on start; `state`, `reported_at` on end |
| Thread log `task_start` body | `source`: `{kind: person}`, `{kind: schedule, grantId}` (a task a schedule starts), `{kind: delegate, parentRunId, byAgent}`, `{kind: report, childRunId, agentUrn, outcome, receiptDigest}` | JSON, additive (log stays v1) | thread recorder |
| `runs.source` | `delegate:<parentRunId>`, `report:<childRunId>` (the second is already reserved in `notifications.rs`) | TEXT | vamd start path |

Older threads have no origin set and read as `person`. Threads with
`created_via = 'grant'` read as `schedule`, with no parent backfill.

## 4. Interfaces

### Routes (approved in the scope)

| Route | Request | Response | Errors |
|---|---|---|---|
| `GET /v1/me` | as today | adds `primaryAgent {agentUrn, label, spaceId, source: user\|node, stale}`; absent when no default is set | as today |
| `PUT /v1/me/primary-agent` | `{agentUrn, spaceId?}`; empty `agentUrn` clears to the node default | 200, the new `primaryAgent` | 404 agent not visible; 403 `agent_not_usable`; 404 Space not yours; 409 `space_agent_mismatch` |
| `GET /v1/node/primary-agent` | operator scope | `{agentUrn, label}` or `{agentUrn: null}` | 403 |
| `PUT /v1/node/primary-agent` | `{agentUrn}`, released agent; empty clears | 200 | 403; 404; 422 `not_released` |
| `GET /v1/spaces/{id}` | as today | each thread adds `origin` | as today |
| `GET /v1/workspaces/{id}/threads/{thread}` | as today | adds `origin`, `children[]` | as today |
| `GET /v1/workspaces/{id}/threads/{thread}/messages` | as today | user-side messages add `author` | as today |

```text
origin   = { kind: "person" | "sub_agent" | "schedule",
             fromSpaceId?, fromThreadId?, fromRunId?,
             startedBy?: { agentUrn, label } }
children = [ { spaceId, threadId, label, agentUrn, agentLabel,
               state: "queued" | "running" | "waiting" | "done" | "failed" | "not_started" } ]
author   = { kind: "you" | "your_agent", agentUrn?, label }   // Part 2 adds "person"
```

The field is `fromThreadId`, not `parentThread`: threads already carry
`parentThread`, meaning "the thread an upgrade continued". All fields are additive.

### Built-in tool `delegate_run`

- **Inputs:** `agentUrn` (required; filled at session start with up to 20 agents
  the person may use, the caller left out), `title` (≤ 80 chars, names the child
  thread), `message` (≤ 32 KiB, must stand alone), `threadId?` (continue an earlier
  child thread of that agent).
- **Output:** `{childRunId, agent {urn, label}, spaceId, threadId, state: started | queued, note}`.
  The note tells the model to end its turn; the result arrives as a report.
- **Side effect:** mutable external, so it asks first by default. Permission target
  `builtin:delegate_run`, under the assistant's own policy. No per-agent target kind.
- **Where:** a vamd host tool beside `run_step` and `step_complete` in
  `host_tools.rs`. No broker, no proto change.

### The report the assistant receives

```text
<vam:report agent="Cornerstone agent" outcome="succeeded" run="run_…" receipt="sha256:…">
Asked: "Last week's completions". Approvals in that run: 1 asked, approved by you.
Output (written by Cornerstone agent, not checked by VAM):
…at most 8 KiB…
</vam:report>
```

### Jig cards

- The `delegate_run` approval is the existing approval card.
- The child's status in the parent thread is one new built-in Jig card,
  `vam.delegation` (agent, title, state, open link). It uses only primitives already
  in the closed catalog, is display only with no action, and vamd updates it in place
  by `card_id` as the child's state changes. It is added the way `vam.change_proposal`
  was: a new entry in `spec/jig/builtins/`, not a new protocol or action kind.

### Squrell App

- Settings, My assistant: pick an agent you may use, then one of its Spaces or "its default".
- Home opens on the assistant's Space and latest thread; other agents stay one tap away.
- In a thread: an `origin` badge ("Started by your assistant", link back), a "Started
  from here" panel from `children`, labelled bubbles from `author`, and the
  `vam.delegation` card through the existing Jig renderer.
- A banner when `primaryAgent.stale` is true.

### Marketplace

One listing, the Squrell assistant: released, `access.default (org, everyone)`,
`builtin:delegate_run: ask`. The operator installs it and sets it as the node default.

## 5. Permissions and safety

- **Only your own agents.** The child runs as the same person under the target
  agent's own spec, permissions, policies, model and budget. The assistant's allow
  never becomes an allow inside the child.
- **Depth one.** `delegate_run` is refused (`delegate_not_from_person`) in any run a
  person did not start: a child, a report turn or a scheduled run.
- **Never itself, never its own Space** (`delegate_self`). The child runs in the
  target agent's default Space, or in the Space of the named child thread.
- **Agent access** is checked when the child starts (`agent_not_usable`).
- **Limits:** at most 4 delegations per task by default, overridable with the vamd
  environment variable `VAMD_MAX_DELEGATIONS_PER_TASK` (`delegate_limit`); a queued
  child waits at most 24 hours; a child cannot create schedules (same loop guard).
- **Setting the primary:** any agent you may use, and a Space you own of that agent.
  The node default must be released and is set with the operator scope used for
  allowed models.
- **Injected text:** the report is fenced and labelled as the child agent's words.
- **Receipts:** the asking run lists `delegations [{childRunId, agentUrn, threadId, state, requestDigest}]`;
  the child names the requesting run and agent; the report run names the child's
  receipt digest. Text stays in the thread; receipts carry digests only.

## 6. Failure paths

| Case | Result |
|---|---|
| vamd restarts while a child runs or before its report | The receipt sweeper queues reports for delegations with no `reported_at`. One report per `child_run_id`. |
| Child VM crashes or times out | Child ends `FAILED`; the report says so. |
| Assistant VM crashes after the approval | The child was recorded before the tool answered, so it still runs and reports. |
| Target Space busy | Child queues, never steers; dropped after 24 h and reported "not started". |
| Access to the target removed before start | Start refused; reported "not started: no access". |
| Parent thread busy when the report arrives | Report queues; several waiting reports join into one task. |
| Stop in the parent | Drops the person's pending messages, never a report. |
| Parent Space deleted, or assistant no longer usable | Not delivered; outbox `delegation.report_undelivered`; result stays in the child thread. |
| Primary agent hidden, or primary Space deleted | `/v1/me` returns the node default with `stale: true`; the stored pick is kept. |
| No node default set | `primaryAgent` absent; the app shows today's agent list. |

## 7. What it changes in existing designs

| Existing design | Effect | Note |
|---|---|---|
| 2026-11-01 primary agent proposal | Deviates (approved in scope) | `delegate_run` is a vamd built-in, not the `vam.delegate` broker. Per-agent targets `agent:<urn>` and `agents:*` are dropped. |
| Work outside chat, decision 6 (loop guard) | Extends | Read as "any run a person did not start" (owner approved P-A, 2026-11-01). Today it checks only `broker:` sources (`grants.rs:204`). |
| Work outside chat, decision 7 (busy means queue) | Builds on | Children and reports queue, never steer. |
| One live task per Space (agent runtime) | Builds on | Why a child never runs in the asking Space. |
| Apps and Spaces: default Space per agent | Builds on | Used unchanged. |
| Agent access | Builds on | Checked at child start and when setting the primary. |
| Run receipt | Extends | Additive host-tier fields, like `requestTrigger`. |
| Thread log v1 | Extends | Additive `source` key on `task_start`. |
| Jig | Extends | One display-only built-in card, `vam.delegation`. |
| Notifications | No change | No new kinds in Part 1. |

## 8. Phases

Each phase gets one spec at `spec/features/primary-agent/<n>-<slug>.md`.

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| PA1 | Primary agent setting: user and node columns, three routes, `primaryAgent` on `/v1/me`, stale fallback, CLI, Squrell assistant listing | M | nothing |
| PA2 | Thread tree fields: `origin`, `children`, `author`, `task_start.source`, written for person and schedule threads | S | nothing (beside PA1) |
| PA3 | Delegation: `delegate_run`, child runs, loop guard, limit, report back, `vam.delegation` card, receipts, scenarios | L | PA2; after the fix-card lane is on `main` |
| PA4 | App, My assistant: settings, open on the assistant, badge, "Started from here", author labels, stale banner | M | PA1 to PA3 JSON frozen |

## 9. Decisions (2026-12-02)

1. No per-agent permission targets; each agent's own policies apply.
2. Cards are Jig cards; no new UI protocol.
3. Delegations per task: default 4, overridable with `VAMD_MAX_DELEGATIONS_PER_TASK`; 24-hour queue limit.
4. With no node default set, the app shows today's agent list.
5. "You're on the default" is a banner from `/v1/me`, not a notification.
