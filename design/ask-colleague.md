# Primary agent, Part 2: Ask a colleague

Status: **approved by the owner 2026-12-05.** Read against VAM `main` at `0d7cdec` and
Squrell-App `main` at `7b3b53c`, then revised after an independent review. Lane branch:
`feat/ask-colleague` (VAM and Squrell-App). Specs: `spec/features/ask-colleague/<n>-<slug>.md`.

Builds on Part 1 as shipped ([primary-agent.md](primary-agent.md)). Scope: the primary agent
scope page (approved 2026-12-01), Part 2. Owner choices made while designing (2026-12-05):
the recipient is picked with an **@ picker in the app** and the request goes **through the
asker's assistant** (not sent as typed); users get **display names**, shown everywhere a
person appears.

## 1. What it solves

Today no agent can reach another person, so people chase colleagues outside VAM, and VAM
knows people only by username. After Part 2 a person tags @Navya and says "ask if she has
the contract details". Navya gets a "Request from Roshan" thread on her own assistant, and
her approved reply comes back into the thread the ask came from. Everyone appears by display
name. Nobody touches anyone else's agents or data.

## 2. How it works

```mermaid
flowchart TD
  R["Roshan types @Na and picks Navya from the list"] --> M["App sends the message with mentions: Navya's user id"]
  M --> MV{"vamd checks each mention: active person, not yourself, not an App key"}
  MV -->|"bad tag"| MX["400, nothing runs"]
  MV -->|"ok"| H["Mention saved on the run or queued message; assistant gets a host line: Roshan mentioned Navya"]
  H --> A["Assistant calls ask_person: to, message"]
  A --> G{"vamd checks: person started this task, Navya was tagged in it, she can use an assistant, limits"}
  G -->|"refused"| E["Typed error, with advice to the model"]
  G -->|"ok"| C1{"Roshan's approval card, always shown: To Navya (@navya), exact message"}
  C1 -->|"Deny"| X["Nothing stored"]
  C1 -->|"Allow once"| V[("requests row, state open")]
  V --> T["vamd opens a thread in Navya's primary Space, making her default Space if needed. No run starts."]
  V --> N1["request.received for Navya"]
  V --> K1["vam.request card in Roshan's thread: sent"]
  T --> W["Navya writes there. Her first task gets the request, fenced as Roshan's words."]
  W --> L["Her assistant works with her own agents and tools"]
  L --> D{"request_reply or request_decline: Navya's approval card with the exact text"}
  D --> END[("request ends: replied or declined")]
  V -.->|"14 days, no answer"| END2[("expired")]
  V -.->|"Navya can no longer receive it"| END3[("closed")]
  END --> Q["vamd queues a report task in Roshan's thread, author Navya"]
  END2 --> Q
  END3 --> Q
  Q --> S["Roshan's assistant wakes and explains it"]
```

```mermaid
sequenceDiagram
  participant RA as Roshan's app
  participant V as vamd
  participant RP as Roshan's assistant (VM)
  participant NA as Navya's app
  participant NP as Navya's assistant (VM)
  RA->>V: GET /v1/people?q=na
  V-->>RA: up to 5 people with label, username, hasAssistant
  RA->>V: POST /v1/runs with message and mentions
  V->>V: check mentions, store on run
  V->>RP: start task, run input mentioned_people, host line
  RP->>V: host tool ask_person with toUserId and message
  V-->>RA: approval card, always
  RA->>V: allow once
  V->>V: requests row, Navya's default Space, request thread row
  V-->>NA: notification request.received
  V-->>RP: requestId, state open
  RP-->>V: task ends, nothing waits
  NA->>V: POST /v1/runs in the request thread
  V->>NP: start task, vam:request fence before her message
  NP->>V: host tool request_reply with text
  V-->>NA: approval card, always
  NA->>V: allow once
  V->>V: state replied, queue report on Roshan's thread
  V-->>RA: notification request.replied
  V->>RP: start report task, source request
  RP-->>RA: explains the reply, shown From Navya
```

```mermaid
stateDiagram-v2
  [*] --> open: Roshan allows ask_person
  open --> replied: Navya approves request_reply
  open --> declined: Navya approves request_decline
  open --> expired: 14 days pass
  open --> closed: Navya deactivated, Space deleted or assistant unusable
  replied --> reported
  declined --> reported
  expired --> reported
  closed --> reported
  reported --> [*]
```

| End state | Notification to the asker | Report `outcome` | Recipient's `request.received` |
|---|---|---|---|
| replied | `request.replied` | `replied`, with her text | cleared |
| declined | `request.declined`, her reason | `declined` | cleared |
| expired | `request.declined`, reason `expired` | `expired` | cleared |
| closed | `request.declined`, reason `undeliverable` | `closed` | cleared |

Each request ends once and reports once. Asking again makes a new request.

## 3. Data

| Where | New field | Type | Written by |
|---|---|---|---|
| `users` | `display_name`: 1 to 64 chars, trimmed, no control characters; may not equal another user's username; not unique. NULL shows the username. | TEXT NULL | the person, or an admin (section 5) |
| new `requests` table | `request_id` (key, `rq_…`), `from_user_id`, `from_run_id`, `from_space_id`, `from_thread_id`, `to_user_id`, `to_space_id`, `to_thread_id`, `message`, `message_digest`, `state` (open, replied, declined, expired, closed), `reply`, `reply_digest`, `reason`, `replied_run_id`, `created_at`, `ended_at`, `reported_at` | TEXT / INTEGER | vamd: `ask_person` on create; reply, decline and the sweep on end; the report path sets `reported_at` |
| `runs` | `mentions`: checked user ids from the send call | JSON NULL | vamd, on `POST /v1/runs` |
| `run_inbox` | `mentions` on a queued or steered message (today the row holds text only, `inbox_store.rs:31-46`) | JSON NULL | vamd, on `POST /v1/runs` to a live task |
| Thread log user message | `mentions [userId]`, ids only | JSON, additive | thread recorder |
| `threads` | `origin_kind = 'request'` (added to `OriginKind`, `spaces.rs:157-185`); `origin_request_id` | TEXT NULL | vamd, when it opens the request thread |
| `runs.source` | `request:<requestId>` on the report task | TEXT | vamd start path |
| notifications | kinds `request.received` (action), `request.replied` (info), `request.declined` (info); subject = request id; added to `Kind::ALL` and notification preferences (`notification_prefs.rs:300`) | existing table | vamd, in the same step as the state change |

Rows, logs and receipts keep user ids; names are looked up when read, so a rename shows
everywhere. Two places keep a snapshot on purpose: the request thread's label ("Request
from Roshan") and the name inside the fence the agents read. The asker's Space and thread
ids stay on the row for routing the reply and are never shown to the recipient.

## 4. Interfaces

### Routes and fields

| Route | Request | Response | Errors |
|---|---|---|---|
| `GET /v1/people?q=` (new) | `q` 2 to 64 chars; scope `runs:write`; App keys refused | up to 5 active people whose display name (any word) or username starts with `q`: `[{userId, label, username, hasAssistant}]`. Never the caller, the bootstrap account or deactivated users. | 400; 403 App key; 429 over 60 a minute per user |
| `POST /v1/runs` (new field) | `mentions: [{userId}]`, at most 4, on a new task or a message to a live task | as today | 400 `mention_invalid:` unknown, deactivated or yourself (one message); 403 from an App key or App run |
| Thread detail | as today | `origin.kind: "request"` with `fromUser`; `request {requestId, from, message, state, createdAt, endedAt?}` on a request thread; no asker Space or thread ids | as today |
| Thread messages | as today | `mentions [person]` on the person's messages; `author.kind: "person"` on a reply report | as today |
| `GET /v1/notifications` | as today | the three kinds. Titles rendered from ids when read. Request or reply text attached when read, fenced: a new attach path (today only approval kinds attach text, `api/notifications.rs:146-171`). | as today |

`person` everywhere means `{userId, label, username}`; `label` is the display name, else the
username. Display-name routes are in section 5.

### Built-in tools

vamd checks and stores. The schemas live in the guest runtime beside `delegate_run`
(`vam-runtime/src/skills.rs:554-597`), so this needs a new runtime image.

| Tool | Inputs | Output | Side effect |
|---|---|---|---|
| `ask_person` | `toUserId`, `message` (at most 4 KiB, must stand alone). The schema lists people tagged at task start (run input `mentioned_people`) as a hint; vamd checks against every message of the task, steers included. | `{requestId, to, state: "open", note}`; the note says to end the turn, the reply comes as a report | asks first, always |
| `request_reply` | `text` (at most 8 KiB); no request id, vamd reads it from the thread | `{requestId, state: "replied"}` | asks first, always |
| `request_decline` | `reason?` (at most 500 chars) | `{requestId, state: "declined"}` | asks first, always |

"Always" means always: an agent gets these tools only with a rule of exactly `ask` (Part 1's
opt-in also accepts `allow`, `delegation.rs:304-320`); publishing an agent with `allow` on them
is refused; and vamd raises the approval card itself whatever the policy says.

Errors: `request_not_from_person`, `request_from_app`, `recipient_not_mentioned` (advice: ask
the person to tag them again), `recipient_not_found`, `recipient_no_assistant`,
`request_limit`, `request_duplicate` (returns the first), `not_a_request_thread`,
`request_closed`.

### What each side's agent sees

```text
Navya's first task in the request thread:
<vam:request from="Roshan (@roshan)" request="rq_…" sent="2026-12-05T10:12+05:30">
Written by Roshan's assistant and approved by Roshan, not checked by VAM:
Do you have the contract details for the renewal? He needs them tomorrow.
</vam:request>
(then Navya's own message)

The asker's report task:
<vam:reply from="Navya (@navya)" request="rq_…" outcome="replied">
Approved by Navya, not checked by VAM:
…at most 8 KiB…
</vam:reply>
```

Names in the fence pass through Part 1's neutralising (`delegation/report.rs:168`).

### Report back

Part 1's report queue is generalised from "delegation" to "report source", with two kinds:
`delegation` and `request` (today joining and ordering assume `report:` runs with a
`delegations` row, `delegation/report.rs:556-565`, `:640-705`). A reply report is queued as
soon as the request ends; it does not wait for the recipient's run to finish or for a
receipt. Reply reports never join with delegation reports: each reply is its own report task,
in the order the requests ended, so each has one author. The restart sweep covers both kinds.

### Jig card and app

- One display-only built-in card, `vam.request` (person, 140-character excerpt, state,
  direction, open link), in `spec/jig/builtins/`. vamd puts it on the asking run, updated in
  place by request id. On the recipient's side the app draws it from the thread's `request`
  field, as run-less grant threads are shown today (`api/threads.rs:470-477`).
- Composer: typing @ opens the people list; a person with `hasAssistant: false` is greyed
  with "can't receive requests yet".
- A request thread opens with the card and a "Request from …" badge; the asker's thread shows
  the card's state and "From …" bubbles. The notifications drawer shows the three kinds;
  `request.received` opens the request thread.

## 5. Display names

Rule: **the server sends the name with every person it returns.** The app never looks a name
up (members cannot list users, `api/users_admin.rs:92`), so names show anywhere with no extra
calls. No batch lookup route.

| Route | Change |
|---|---|
| `PUT /v1/me/display-name` (new) | `{displayName}`, empty clears; `Idempotency-Key`; 400 `display_name_invalid:` |
| `PUT /v1/users/{id}/display-name` (new) | same, `users:admin`; 403, 404 |
| `POST /v1/users` | optional `displayName` |
| Login answer, `GET /v1/me`, `GET /v1/users` | add `displayName` (header right from the first screen) |
| Agent access requests, marketplace owners, thread `author` and `origin`, people list, notifications | each person becomes `{userId, label, username}`, filled by the server |

App places that switch from username to display name: header profile icon and menu
(`DashboardHeader.tsx:76`), Profile page with an edit field (`ProfilePage.tsx`), org users
list and create dialog, access requests (`agentAccess.ts:49`), marketplace owner lines
(`MarketplacePolicyDetailView.tsx`), the @ list, chips, request cards and reply bubbles. The
username stays as a small second line where two people could share a name.

Every member sees the display name and username of active people through the people list.
Usernames are often email addresses (owner accepted, 2026-12-05).

CLI: `vam users create --display-name`, a name column in `vam users list`,
`vam users set-name <id> <name>` for admins.

## 6. Permissions and safety

- **The person picks the recipient, not the agent.** `ask_person` sends only to someone
  tagged in that task.
- **Nothing leaves without approval,** every time (section 4).
- **No access across people.** The recipient's work runs as her, under her assistant's rules
  and her connections. The asker's agent sees only the text she approved; she never sees the
  asker's Space, thread or files.
- **People only, not Apps.** App and API keys record runs as person runs today
  (`api/run_start.rs:110`), so they are refused explicitly: no mentions, no `ask_person` in a
  run with an `app_id`, no people list.
- **Depth one.** `ask_person` is refused in any run a person did not start (report, child,
  schedule).
- **Names can't impersonate.** A display name may not equal another user's username, is
  neutralised in fences and cards, and the username is shown beside it on request cards and
  in the fence.
- **Limits** (vamd environment overrides): 4 mentions per message, 4 requests per task, 20 a
  day per sender, 3 open from one person to another; the same message to the same person
  within 24 hours returns the first request; people list 60 a minute per user.
- **Receipts** (ids and digests only): the asking run lists `requests [{requestId, toUserId,
  messageDigest}]`; the replying run lists `replies [{requestId, fromUserId, decision,
  textDigest}]` with her approval; the report run names the request and the replying run id
  (its receipt may not exist yet, so linked by run id, not digest).

## 7. Failure paths

| Case | Result |
|---|---|
| Recipient never used her assistant (no default Space) | vamd makes her default Space for that agent (`spaces.rs:449`), as first use does. If she cannot use the agent: `recipient_no_assistant`, nothing stored. |
| vamd restarts after a reply, before the report | The report sweep queues it; one report per request. |
| Recipient's VM crashes after she approves | The reply was stored before the tool answered; it is delivered. |
| Second reply or decline | `request_closed`; the first stands. |
| Recipient mid-task in her primary Space | The thread still opens; her message waits its turn. |
| Tag sent while the asker's task is busy | The mention rides on the queued message and counts when delivered. |
| "Now ask her" in a later task without a new tag | `recipient_not_mentioned`; the assistant asks the person to tag again. |
| Tagged person deactivated before `ask_person` | `recipient_not_found`. |
| No answer in 14 days | Expired; the asker's report says so. |
| Recipient deactivated, Space deleted, or assistant unusable | Closed on the next sweep; report says "could not be delivered". |
| Recipient changes her primary agent | Open request threads stay; new ones go to the new assistant. |
| Asker's thread or Space deleted, or asker deactivated | No report task; outbox event `request.reply_undelivered`; `request.replied` still carries the text when read. |
| Asker's thread busy, or Stop pressed | The report queues, never steers; Stop never drops it. |
| New vamd, old runtime image | Tools not offered (no schema); the listing waits for both (AC4). |

## 8. What it changes in existing designs

| Existing design | Effect | Note |
|---|---|---|
| Scope: "no proto change" | Deviates (owner approved 2026-12-05) | Proto changes: `CreateRunRequest` (mentions), `CreateUserRequest`, `UserAccount`, `GetMeResponse` and the login answer (displayName), two new PUT request messages. Baseline and OpenAPI regenerated. Brokers and HSP untouched. |
| User accounts and directory | Deviates (owner approved 2026-12-05) | `display_name`, two routes to set it, `GET /v1/people`. Not in the scope. |
| `POST /v1/runs` and the inbox | Deviates (owner approved 2026-12-05) | `mentions` field; a message to a live task (today prompt only, `api/inbox.rs:488-499`) may also carry mentions. Replaces the scope's `people_find` tool. |
| Guest runtime | Extends | Three tool schemas, run input `mentioned_people`; new image on every node. |
| Notifications decision 8 | Deviates (approved in scope) | vamd opens a thread for the recipient; the notification itself still never enters a thread or a model; no run until she writes. |
| Notifications decision 4 | Extends | New read-time attach for request kinds; titles rendered from ids when read. |
| Part 1 report back | Extends | Two report sources; reply reports don't join or wait for a receipt. |
| Part 1 opt-in (`ask` or `allow`) | Extends | These three tools accept `ask` only. |
| Part 1 thread fields, primary setting, default Space | Builds on | Fills reserved `origin.kind request` and `author.kind person`. |
| Run-less threads | Builds on | Grant threads already exist without a run. |
| Work outside chat decision 6, Jig, receipts, thread log v1 | Builds on | Same loop guard; one display-only card; additive fields. |

## 9. Phases

Every phase includes its OpenAPI, CLI and scenarios.

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| AC0 | Display names in VAM: column, two PUT routes, `displayName` on create, login, `/v1/me`, users list, server-filled `person` on existing person fields, CLI | S | nothing |
| AC1 | Tag and send: `GET /v1/people`, `mentions` on runs and inbox, `requests` table, `ask_person` (runtime + vamd), request thread on the recipient's primary, fenced request in her first task, `request.received`, `vam.request` card, asking-run receipt | M | AC0 |
| AC2 | Answer and report back: `request_reply`, `request_decline`, generalised report queue, expiry and close sweep, the other two kinds, receipt chain | M | AC1 |
| AC3a | App names: header icon and menu, Profile edit, org users, access requests, marketplace owners | S | AC0 JSON frozen |
| AC3b | App requests: @ picker and chips, request thread card and badge, asker card states, "From" bubbles, notification kinds | M | AC1 and AC2 JSON frozen |
| AC4 | Squrell PA 1.2.0 listing with the three tools on `ask` | S | AC2 released; new vamd and runtime image on every node |

AC0 and AC3a can ship first.

## 10. Decisions (owner, 2026-12-05)

1. Recipient picked with an @ picker; the request goes through the asker's assistant.
2. Approved: `GET /v1/people`, `mentions`, display names with two routes, and the proto
   changes in section 8. Members see colleagues' display names and usernames.
3. An unanswered request expires after 14 days; the asker is told (`request.declined`,
   reason `expired`). No nudges, no deadlines.
4. Both the person and an admin may set a display name.
5. No sender blocking or admin ask rules in v1.
6. Decline only through the assistant; no Decline button.
7. Text only, no files.
8. A tag counts only in the task that carried it.
