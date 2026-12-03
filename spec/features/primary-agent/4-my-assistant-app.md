---
feature: primary-agent
code: PA
lane: feat/primary-agent
phase: PA4
title: My assistant in the Squrell App
status: shipped
shipped_at: 2026-12-03  # release PR feat/primary-agent into main
verified_at: 2026-12-02  # Squrell-App #49-#57 on its feat/primary-agent lane; whole-phase review clean
approved_by: Roshan
approved_at: 2026-12-02  # PR #283, all 12 recommendations taken; two-group build order
design: design/primary-agent.md (section 4 "Squrell App", section 6 last two rows, section 8 row PA4, section 9 decisions 4 and 5)
tracker: .cursor/workstreams/primary-agent.md (PA4 section made at /build)
new_routes: []      # PA4 adds no vamd route, field, protocol or Jig action
changed_routes: []  # it only reads JSON frozen by PA1 to PA3
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - With no node default set, the app shows today's agent list (design section 9 decision 4; tracker locked 1).
  - "You're on the default" is the `stale` flag on /v1/me, shown as a banner, never a notification (design decision 5; locked 2).
  - Cards are Jig cards; no new UI protocol (design decision 2; locked 4).
  - Hidden answers like a missing URN (404); visible but not usable is 403 `agent_access_required:` (locked 6, 7; PA1 owner decision 1; PA3 owner decision 4).
  - /v1/me stays read-only; `spaceId` is left out until the default Space exists (locked 10; PA1 owner decision 3).
  - A node default the caller cannot use counts as none; a stale pick is kept (locked 11; PA1 owner decisions 4, 5).
  - Missing, foreign or shared-App Space is 404; own Space of another agent is 409 `space_agent_mismatch:` (locked 12; PA1 owner decision 6).
  - Both PUTs need `Idempotency-Key` (locked 14; PA1 owner decision 8).
  - The origin link is `fromThreadId`, never `parentThread` (locked 18).
  - All new response fields are additive; no route is added (locked 20).
  - `author.label` for `you` is `You` (PA2 owner decision 3); other thread-listing routes get `origin` only if PA4 needs it (PA2 owner decision 6).
  - The child thread's first message reads `your_agent` naming the assistant; a joined report's `author` may have no `agentUrn` (PA3 owner decisions 7, 8).
  - `vam.delegation` is host-only, never a guest `show` (PA3 owner decision 10); its data carries `spaceId` and `threadId` and PA4 decides the tap (PA3 owner decision 11).
---

# PA4: My assistant in the Squrell App

Notes:

- **Build order (owner, 2026-12-02).** PA4 builds in two groups so it need not wait for PA3.
  **Group 1, starts now:** PA-R301 to PA-R319, PA-R324 to PA-R331, PA-R334, PA-R336, PA-R338 to
  PA-R340 (assistant on `/v1/me`, picker, Home, banner, desktop command, thread read, badge, panel,
  author labels). These read fields PA1 and PA2 already serve; until PA3 writes them, `origin` is
  `person`/`schedule`, `children` is `[]` and `author` is `you`, so their scenarios use mocked data.
  **Group 2, after PA3's JSON is on the lane** (`spec/jig/builtins/delegation.json`, PA-R222; filled
  `children`, PA-R221; `author.kind: your_agent`, PA-R227; card events, PA-R223): PA-R320 to PA-R323,
  PA-R332, PA-R333, PA-R335 and PA-R337 (the `vam.delegation` card, its tap and the refresh while a
  child runs). The phase closes with one pass of the group 1 badge, panel and label scenarios
  against the lane's real PA3 JSON.
- **How proofs run.** Squrell-App has no PR workflow that runs tests (`.github/workflows/` holds
  only `deploy-vam-fe.yml` and `release.yml`). The build thread runs `yarn test` (vitest),
  `yarn test:e2e --project='Desktop Web' e2e/my-assistant.spec.ts` (Playwright against
  `yarn dev`, vamd mocked) and, for PA-R313, `cargo test` in `src-tauri`, and pastes the results
  into each PR until the Squrell-App PR test workflow (owner decision 11) lands, as its own
  Squrell-App PR before group 1's first wave; after that CI runs them.
- **Scenario names.** App scenarios are Playwright test titles in a new file
  `e2e/my-assistant.spec.ts`, with a new stateful mock `e2e/fixtures/myAssistantMock.ts` in the
  style of `e2e/fixtures/appsMock.ts`. Requirement ids never appear in test or fixture files.
- **Owner decisions.** Roshan took all twelve recommendations on 2026-12-02; a requirement that
  rests on one says "(owner decision <n>)".
- **Refusal code.** The design's `agent_not_usable` is superseded by `agent_access_required:`
  (PA3 owner decision 4, locked 7); the app matches only the latter.
- File and line references are Squrell-App `main` at `7d49aa7` unless they name VAM.

## Intent

The app opens on the person's assistant, lets them choose it, and shows hand-offs plainly: where a
thread came from, what a thread started, who wrote each message, and the live status card of each
hand-off. It reads only what PA1 to PA3 already serve.

## Out of scope

- Any vamd change: no new route, response field, event, protocol or Jig action (front matter).
- The `delegate_run` approval: it is the existing approval card, unchanged.
- Notifications of any kind (locked 2), and any operator screen for the node default (`vam node pa`
  covers it).
- Part 2 kinds (`origin.kind: request`, `author.kind: person`); the app ignores unknown kinds.
- `origin` on other thread-listing routes (PA2 owner decision 6): **not needed.** The app lists a
  Space's threads only from `GET /v1/spaces/{id}` (`services/workspaces.ts:776-786`), which already
  carries `origin`, and never calls `GET /v1/workspaces/{id}/threads`.
- Any sidebar change (owner decision 12) and a badge for schedule threads (owner decision 10).
- Folding or parsing a report's text (owner decision 9); a push stream for child state (owner
  decision 8); a new `/v1/me` field to name a lost pick or warn with no usable default (owner
  decision 6).

## Requirements

### Reading the assistant from `/v1/me`

**PA-R301** WHEN the app reads `GET /v1/me` THE SYSTEM SHALL keep `primaryAgent` (`agentUrn`, `label`,
optional `spaceId`, `source`, `stale`) on the stored identity, read an absent field as no assistant,
and read one without `agentUrn` or `label` as absent (today `normalizeMePayload` drops every unknown
field, `types/vam.ts:309-359`).
Proves: Unproven (unit test: src/types/vam.me.test.ts::keeps primaryAgent from /v1/me and drops a malformed one)
Contract: GET /v1/me, 200, `primaryAgent` (PrimaryAgent)
Status: met

**PA-R302** WHEN the identity is restored from local storage at start-up THE SYSTEM SHALL keep the
saved `primaryAgent` until the live `/v1/me` answer replaces it, including replacing it with none.
Proves: Unproven (unit test: src/types/vam.me.test.ts::a live /v1/me without primaryAgent clears the saved one)
Contract: GET /v1/me, 200, `primaryAgent` (PrimaryAgent)
Status: met

### Home opens on the assistant

**PA-R303** WHEN `primaryAgent` is present, the agent list has loaded and contains
`primaryAgent.agentUrn`, and the app opens on a placeholder address (`/`, the
`/workspaces/default/threads/new` default after sign-in, or an unknown path; `routes/AppRoutes.tsx:80`,
`:152-155`, `:201-204`) THE SYSTEM SHALL make `primaryAgent.agentUrn` the active agent and open its
`spaceId` on that Space's latest thread, or a new thread there when it has none (owner decisions 3, 7).
Proves: home-opens-on-the-assistant-space-and-latest-thread
Contract: GET /v1/me `primaryAgent.agentUrn`, `primaryAgent.spaceId`; GET /v1/agents; GET /v1/spaces/{id} `threads[]`
Status: met

**PA-R304** WHEN `primaryAgent` is present without `spaceId` THE SYSTEM SHALL open the assistant on
the `default` Space placeholder with a new thread, so the first message lands in that agent's
default Space as today (`services/spaces.ts:60-62`).
Proves: home-opens-the-assistant-before-its-space-exists
Contract: GET /v1/me `primaryAgent` (no `spaceId`)
Status: met

**PA-R305** WHEN `primaryAgent` is absent THE SYSTEM SHALL open exactly as today: the first listed
agent on its most recent Space and thread (`layouts/AppLayout.tsx:503-553`, `:589-591`).
Proves: home-without-an-assistant-opens-the-agent-list-as-today
Contract: GET /v1/me (no `primaryAgent`)
Status: met

**PA-R331** WHEN `primaryAgent` is present but the agent list fails to load, or loads without
`primaryAgent.agentUrn`, THE SYSTEM SHALL open as PA-R305 does (owner decision 7).
Proves: home-falls-back-when-the-assistant-is-not-in-the-agent-list
Contract: GET /v1/me `primaryAgent.agentUrn`; GET /v1/agents
Status: met

**PA-R306** WHEN the address names an agent, Space or thread THE SYSTEM SHALL open that and not
move the person to the assistant.
Proves: another-agent-stays-one-tap-away
Contract: GET /v1/me `primaryAgent`
Status: met

**PA-R325** WHEN the person picks another agent in the sidebar THE SYSTEM SHALL open that agent as
today, with the sidebar still listing every agent from `GET /v1/agents`.
Proves: another-agent-stays-one-tap-away
Contract: GET /v1/agents
Status: met

### Settings: My assistant

**PA-R307** WHEN the person opens the My assistant section (on the Profile page; owner decision 1) THE SYSTEM SHALL show the current assistant's `label` and whether it is their
own pick (`source: user`) or the default (`source: node`), or that none is set.
Proves: a-member-picks-their-assistant-and-home-follows
Contract: GET /v1/me `primaryAgent.label`, `primaryAgent.source`
Status: met

**PA-R308** WHEN the person changes their assistant THE SYSTEM SHALL offer the agents from
`GET /v1/agents` (the agents they may use; `services/agents.ts:581`) and, for the chosen agent,
"Its default" followed by that agent's own Spaces from `GET /v1/spaces?agentUrn=`
(`services/workspaces.ts:739`) (owner decision 4).
Proves: a-member-picks-their-assistant-and-home-follows
Contract: GET /v1/agents; GET /v1/spaces?agentUrn=
Status: met

**PA-R309** WHEN the person saves a choice THE SYSTEM SHALL send `PUT /v1/me/primary-agent` with
`{agentUrn}` for "Its default" or `{agentUrn, spaceId}` for a named Space, and a new
`Idempotency-Key` for each save.
Proves: a-member-picks-their-assistant-and-home-follows
Contract: PUT /v1/me/primary-agent (PutMyPrimaryAgentRequest, IdempotencyKeyHeader)
Status: met

**PA-R310** WHEN the person chooses to go back to the default THE SYSTEM SHALL send
`PUT /v1/me/primary-agent` with an empty `agentUrn`.
Proves: a-member-clears-their-assistant-back-to-the-default
Contract: PUT /v1/me/primary-agent, empty `agentUrn`
Status: met

**PA-R311** WHEN `PUT /v1/me/primary-agent` answers 200 THE SYSTEM SHALL store the returned
`primaryAgent`, or its absence, on the identity at once, so the section, the banner and the next
Home open follow it without a reload.
Proves: a-member-picks-their-assistant-and-home-follows, a-member-clears-their-assistant-back-to-the-default
Contract: PUT /v1/me/primary-agent, 200 (PutMyPrimaryAgentResponse)
Status: met

**PA-R312** WHEN `PUT /v1/me/primary-agent` answers 404, 403 with `agent_access_required:`, 409 with
`space_agent_mismatch:`, or any other error (a 403 without that marker, such as a key with no user
account, counts as any other error) THE SYSTEM SHALL keep the previous assistant shown, leave the
stored identity unchanged, and show the owner decision 5 message for that case: 404 "That agent
or Space is no longer available to you." and reload the lists; 403 "You need access to <agent>
first." with a link to its Marketplace page; 409 "That Space belongs to a different agent." and
reload the Spaces; any other "Could not save your assistant. Try again."
Proves: an-assistant-pick-refusal-is-explained
Contract: PUT /v1/me/primary-agent, 403, 404, 409
Status: met

**PA-R313** WHEN the app runs as the desktop (Tauri) build THE SYSTEM SHALL carry `primaryAgent`
through its `MeInfo` (`src-tauri/src/vamd.rs:35-58`, which drops unknown fields today) and send the
PUT through a new Tauri command `put_my_primary_agent` (`src-tauri/src/lib.rs`, beside
`put_allowed_models` at `:849`) with its `Idempotency-Key`, as the web build does.
Proves: Unproven (unit tests: src-tauri/src/vamd.rs::me_info_keeps_primary_agent;
src-tauri/src/vamd.rs::put_my_primary_agent_sends_the_idempotency_key_and_path, a `serve_once`
test like `access_commands_send_the_idempotency_key_and_path` at `:3207`)
Contract: GET /v1/me `primaryAgent`; PUT /v1/me/primary-agent
Status: met

### Stale banner

**PA-R314** WHEN `primaryAgent.stale` is true THE SYSTEM SHALL show a banner on the chat page that
says the person is on the default assistant, names `primaryAgent.label`, and links to the My
assistant section (owner decision 1).
Proves: a-stale-assistant-shows-the-default-banner
Contract: GET /v1/me `primaryAgent.stale`, `primaryAgent.label`
Status: met

**PA-R326** WHEN `primaryAgent.stale` reads false or `primaryAgent` is absent THE SYSTEM SHALL show
no stale banner.
Proves: a-stale-assistant-shows-the-default-banner, home-opens-on-the-assistant-space-and-latest-thread
Contract: GET /v1/me `primaryAgent.stale`
Status: met

### In a thread

**PA-R315** WHEN a thread opens THE SYSTEM SHALL read `GET /v1/workspaces/{id}/threads/{thread}`
for its `origin` and `children` (the app reads only `.../messages` today,
`services/workspaces.ts:998-1020`).
Proves: a-child-thread-shows-where-it-came-from, started-from-here-lists-the-children-and-opens-one
Contract: GET /v1/workspaces/{id}/threads/{thread}, 200, `origin` (ThreadOrigin), `children` (ThreadChild[])
Status: met

**PA-R334** WHEN that thread read fails THE SYSTEM SHALL show the thread and its messages as today,
with no badge and no panel.
Proves: started-from-here-lists-the-children-and-opens-one
Contract: GET /v1/workspaces/{id}/threads/{thread}, error
Status: met

**PA-R316** WHEN the open thread's `origin.kind` is `sub_agent`, whatever its other fields, THE
SYSTEM SHALL show the badge "Started by your assistant" linking to `fromThreadId` in `fromSpaceId`,
under the agent `startedBy.agentUrn` when present.
Proves: a-child-thread-shows-where-it-came-from
Contract: GET /v1/workspaces/{id}/threads/{thread} `origin.kind`, `fromSpaceId`, `fromThreadId`, `startedBy`
Status: met

**PA-R330** WHEN the open thread's `origin.kind` is anything other than `sub_agent`, or `origin` is
absent, THE SYSTEM SHALL show no origin badge.
Proves: a-child-thread-shows-where-it-came-from
Contract: GET /v1/workspaces/{id}/threads/{thread} `origin.kind`
Status: met

**PA-R317** WHEN the open thread's `children` is not empty THE SYSTEM SHALL show a "Started from
here" panel with one row per child in the order served, each showing `label`, `agentLabel` and
`state`.
Proves: started-from-here-lists-the-children-and-opens-one
Contract: GET /v1/workspaces/{id}/threads/{thread} `children` (ThreadChild)
Status: met

**PA-R327** WHEN the open thread's `children` is empty THE SYSTEM SHALL show no "Started from
here" panel.
Proves: started-from-here-lists-the-children-and-opens-one
Contract: GET /v1/workspaces/{id}/threads/{thread} `children: []`
Status: met

**PA-R328** WHEN the person taps a row of the "Started from here" panel THE SYSTEM SHALL open that
child's thread from its `spaceId` and `threadId`, under the agent `agentUrn`.
Proves: started-from-here-lists-the-children-and-opens-one
Contract: ThreadChild `spaceId`, `threadId`, `agentUrn`
Status: met

**PA-R318** WHEN a user-side message has `author.kind: your_agent` THE SYSTEM SHALL label its bubble
"From <author.label>" and not show it as the person's own message (`services/workspaces.ts:888-985`
drops `author` today).
Proves: a-report-shows-as-from-the-other-agent
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages `records[].author` (MessageAuthor)
Status: met

**PA-R329** WHEN a user-side message has `author.kind: you`, or no `author`, THE SYSTEM SHALL show it
as the person's own message, as today.
Proves: a-report-shows-as-from-the-other-agent
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages `records[].author`
Status: met

**PA-R319** WHEN a `your_agent` message is shown THE SYSTEM SHALL render its text as plain text,
never as markdown links, images or HTML, because it is another agent's words (design section 5,
injected text).
Proves: a-report-shows-as-from-the-other-agent
Contract: GET /v1/workspaces/{id}/threads/{thread}/messages `records[].message`
Status: met

**PA-R336** WHEN the stale banner shows THE SYSTEM SHALL word it "Your chosen assistant isn't
available right now, so you're using <label>, the default." with a "Choose another" link to the My assistant section (owner decision 6).
Proves: a-stale-assistant-shows-the-default-banner
Contract: GET /v1/me `primaryAgent.stale`, `primaryAgent.label`
Status: met

**PA-R340** WHEN the person dismisses the stale banner THE SYSTEM SHALL hide it for the current app
session only, and show it again on the next app open while `stale` stays true (owner decision 6).
Proves: a-stale-assistant-shows-the-default-banner
Contract: GET /v1/me `primaryAgent.stale`
Status: met

**PA-R338** WHEN the "Started by your assistant" badge shows and `origin.startedBy.label` is present
THE SYSTEM SHALL show that label as the badge's tooltip (owner decision 10).
Proves: a-child-thread-shows-where-it-came-from
Contract: ThreadOrigin `startedBy.label`
Status: met

**PA-R339** WHEN the My assistant section opens and `primaryAgent` is absent THE SYSTEM SHALL say
"None set, the app opens your agent list" and still offer a pick (owner decision 7).
Proves: home-without-an-assistant-opens-the-agent-list-as-today
Contract: GET /v1/me, no `primaryAgent`
Status: met

### The `vam.delegation` card

**PA-R320** WHEN PA4 is built THE SYSTEM SHALL vendor VAM's `spec/jig` from the lane with
`builtins/delegation.json` byte for byte, add it to the built-in list (`jig/registry.ts:92-100`),
add `"builtins/delegation.json"` to `SPEC_FILES` in the order of VAM's `FILES`
(`crates/vam-spec/src/jig.rs:38-50`, sorted by path, so between `builtins/change_proposal.json`
and `builtins/fix.json`), pin the new digest (`jig/specDigest.ts:12-28`), and update the registry test
"loads the seven built-ins and the 14 primitives" (`jig/check.test.ts:57`) to eight built-ins.
Proves: Unproven (unit tests: src/jig/specDigest.test.ts::matches the digest pinned from vam;
src/jig/specDigest.test.ts::holds exactly the files the digest covers;
src/jig/check.test.ts::loads the eight built-ins and the 14 primitives)
Contract: VAM spec/jig/builtins/delegation.json (PA-R222)
Status: met

**PA-R321** WHEN an `outbox.card` event with `source: host` names `vam.delegation` and its data
passes the built-in's input check THE SYSTEM SHALL paint it in the thread through the existing Jig
painter (`jig/paint.ts`, `components/chat/jigs/SkillCard.tsx`); today only `vam.progress` is
accepted (`utils/outbox.ts:52-62`).
Proves: the-delegation-card-shows-and-updates-in-place
Contract: run events `outbox.card` {jig, data, card_id, source: host}; delegation.json `inputSchema`
Status: met

**PA-R332** WHEN a later host `vam.delegation` card arrives with the same `card_id` (the child run
id) THE SYSTEM SHALL replace the earlier card where it stands.
Proves: the-delegation-card-shows-and-updates-in-place
Contract: run events `outbox.card` `card_id`
Status: met

**PA-R333** WHEN a host `vam.delegation` card's data fails the built-in's input check THE SYSTEM
SHALL paint nothing for it.
Proves: the-delegation-card-shows-and-updates-in-place; Unproven (unit test:
src/utils/outbox.test.ts::paints nothing for a vam.delegation card whose data fails the check)
Contract: delegation.json `inputSchema`
Status: met

**PA-R322** WHEN `vam.delegation` arrives any other way (a `show` tool call in the thread log, or an
`outbox.card` without `source: host`) THE SYSTEM SHALL not paint it.
Proves: Unproven (unit test: src/utils/outbox.test.ts::paints vam.delegation only from a host card event)
Contract: PA3 owner decision 10 (host-only card)
Status: met

**PA-R323** WHEN a thread is reloaded THE SYSTEM SHALL rebuild its `vam.delegation` cards from the
asking runs' events, as it rebuilds tool cards today (`context/WorkspaceChatContext.tsx:433-449`),
by adding a host-card filter beside `toolCardEvents` (`utils/chatInbox.ts:210-212`, which keeps only
`source: "tool"` today), and keep the newest card for each `card_id`.
Proves: the-delegation-card-shows-and-updates-in-place (reload step); Unproven (unit test:
src/utils/chatInbox.test.ts::keeps host vam.delegation cards from a finished run's events)
Contract: GET /v1/runs/{id}/events `outbox.card` (source: host)
Status: met

**PA-R335** WHEN the person taps a painted `vam.delegation` card THE SYSTEM SHALL open the child
thread from the card's `spaceId` and `threadId`, under the agent of the matching `children` entry,
or by the agent-less route `workspaces/:workspaceId/threads/:threadId` when none matches yet; the
tap is app chrome around the card, not a Jig action (owner decision 2).
Proves: the-delegation-card-shows-and-updates-in-place
Contract: delegation.json data `spaceId`, `threadId`; ThreadChild
Status: met

**PA-R337** WHEN the open thread has a child in `queued`, `running` or `waiting` THE SYSTEM SHALL
re-read `GET /v1/workspaces/{id}/threads/{thread}` and the run list every 10 seconds and on window
focus, stop once every child has ended, and show on the card the `children` state of the same
`threadId` when it differs from the card's (owner decision 8).
Proves: a-running-child-refreshes-until-it-ends
Contract: GET /v1/workspaces/{id}/threads/{thread} `children[].state`; GET /v1/runs
Status: met

### Staying inside the frozen JSON

**PA-R324** WHEN PA4 ships THE SYSTEM SHALL call only vamd routes the app already calls plus
`PUT /v1/me/primary-agent` and `GET /v1/workspaces/{id}/threads/{thread}`.
Proves: every scenario in e2e/my-assistant.spec.ts (its mock answers 404 to any other vamd path and
the test fails if one is called)
Contract: docs/api/openapi.yaml
Status: met

## Scenarios to add (pending)

All in `e2e/my-assistant.spec.ts`, Desktop Web project, vamd mocked by `myAssistantMock.ts`.

- `home-opens-on-the-assistant-space-and-latest-thread`: given `/v1/me` with `primaryAgent`
  (`spaceId` `sp_a`, `source: user`, `stale: false`) and two agents in `GET /v1/agents`; when the
  app opens at `/`; then it lands on the assistant's Space `sp_a` and its newest thread, with the
  assistant as the active agent and no stale banner.
- `home-opens-the-assistant-before-its-space-exists`: given `primaryAgent` with no `spaceId`; when
  the app opens; then it shows the assistant on the `default` Space with a new thread, and the
  first message's run is sent with no Space id.
- `home-without-an-assistant-opens-the-agent-list-as-today`: given `/v1/me` with no
  `primaryAgent`; when the app opens; then the first listed agent opens on its most recent Space
  and thread.
- `home-falls-back-when-the-assistant-is-not-in-the-agent-list`: given `primaryAgent` naming an
  agent missing from `GET /v1/agents`, and then a run where `GET /v1/agents` answers 500; when the
  app opens each time; then it opens as with no assistant (the first listed agent, or today's
  error state for a failed list).
- `another-agent-stays-one-tap-away`: given an assistant; when the app opens at a deep link to
  another agent's thread, and later the person picks a third agent in the sidebar; then each opens
  where asked and the sidebar lists every agent.
- `a-member-picks-their-assistant-and-home-follows`: given `source: node`; when the person opens
  the My assistant section, picks agent B and one of its Spaces, and saves; then the PUT carries
  `agentUrn`, `spaceId` and an `Idempotency-Key`, the section shows B as their own pick, and
  opening `/` lands on that Space.
- `a-member-clears-their-assistant-back-to-the-default`: given `source: user`; when the person
  goes back to the default; then the PUT has an empty `agentUrn` and the section shows the
  returned default (or none when the answer has no `primaryAgent`).
- `an-assistant-pick-refusal-is-explained`: given assistant A shown and the mock answering 404,
  then 403 `agent_access_required:`, then 409 `space_agent_mismatch:`, then 403 with no marker,
  then 500; when the person saves agent B each time; then the first three show their own messages,
  the last two show the same "any other error" message, the section still shows A after each, the
  stored identity (`vam_saved_user`) still holds A, and opening `/` still lands on A.
- `a-stale-assistant-shows-the-default-banner`: given `primaryAgent` `source: node`, `stale: true`;
  when the chat opens; then a banner names the default's label and links to the My assistant
  section with the owner decision 6 wording; dismissing it hides it until the app is reopened; after
  a pick that answers `stale: false`, the banner is gone.
- `a-child-thread-shows-where-it-came-from`: given a thread whose read has `origin.kind: sub_agent`
  with `fromSpaceId`, `fromThreadId` and `startedBy`; when it opens; then "Started by your
  assistant" shows with `startedBy.label` as its tooltip and tapping it opens the asking thread; a `person` thread and a `schedule`
  thread show no badge.
- `started-from-here-lists-the-children-and-opens-one`: given a thread read with two `children`
  (`running`, `done`); when it opens; then the panel lists both in order with label, agent and
  state, and tapping one opens its thread; a thread with `children: []` has no panel; a thread
  whose read answers 500 still shows its messages, with no badge and no panel.
- `a-report-shows-as-from-the-other-agent`: given messages where one user record has
  `author.kind: your_agent`, label "Cornerstone agent", and text holding a markdown link; when the
  thread opens; then that bubble reads "From Cornerstone agent", is not styled as the person's,
  and shows the link as plain text; the person's own messages (`author.kind: you`, and one with no
  `author`) look as today.
- `the-delegation-card-shows-and-updates-in-place`: given run events with a host `vam.delegation`
  card, `card_id` the child run id, at `running`, then the same `card_id` at `done`, then a host
  `vam.delegation` card with another `card_id` whose data fails the check; when the thread is open;
  then one card shows, ending at `done`, and nothing paints for the bad card; after a reload, the
  same single card shows at `done`; tapping it opens the child thread.
- `a-running-child-refreshes-until-it-ends`: given a thread read whose one child is `running` and a
  card at `running`; when the mock's next thread read answers `done`; then within one refresh the
  panel and the card show `done`, and no further thread reads are made.

## Owner decisions (Roshan, 2026-12-02)

All twelve recommendations were taken. Each **Recommended** below is the decision. Owner decision 6
keeps `/v1/me` unchanged (no new field); owner decision 11 adds a Squrell-App PR test workflow.

1. **Where the picker lives.** The app has no member settings page; the Profile page
   (`pages/ProfilePage.tsx:206-268`) holds Details and Password sections, and Org settings is for
   admins. **Recommended:** a "My assistant" section on the Profile page, under Details; the banner
   links there (`/profile#my-assistant`).
2. **What tapping the `vam.delegation` card does** (PA3 owner decision 11). **Recommended:** the
   whole card opens the child thread at `/agents/<agent>/workspaces/<spaceId>/threads/<threadId>`
   from the card's data, with the agent taken from the matching `children` entry and, if none
   matches yet, the agent-less route `workspaces/:workspaceId/threads/:threadId`
   (`routes/AppRoutes.tsx:164-167`). The tap is app chrome around the painted card, not a Jig
   action, so the card stays display-only and the catalog is unchanged. Adds one requirement and
   one scenario step.
3. **What "Home" means.** **Recommended:** only the placeholder addresses in PA-R303 (`/`, the
   sign-in default, unknown paths), every time one is opened, including the Profile page's Back
   fallback (`ProfilePage.tsx:116`). Addresses that name an agent, Space or thread always win
   (PA-R306); a saved sign-in redirect keeps working as today.
4. **How the picker lists agents and Spaces.** **Recommended:** agents from `GET /v1/agents`, which
   lists only agents the person may use (VAM `design/agent-access.md` section 2.3), drafts marked as
   they are in the sidebar; Spaces from `GET /v1/spaces?agentUrn=` as served, newest first. If a
   listed Space turns out to be a shared App's, the PUT's 404 covers it. No new route.
5. **Message for each PUT refusal** (PA-R312). **Recommended**, reusing the classifier in
   `types/agentAccess.ts:222-237`: 404 "That agent or Space is no longer available to you." and the
   lists reload; 403 with `agent_access_required:` "You need access to <agent> first." with a link
   to its Marketplace page to ask; 409 "That Space belongs to a different agent." and the Spaces
   reload; anything else (a 403 without the marker included) "Could not save your assistant. Try
   again."
6. **Banner wording and dismissal** (PA-R314). **Recommended:** "Your chosen assistant isn't
   available right now, so you're using <label>, the default." with "Choose another"; dismissible
   for the current app session only (session storage), back on the next open while `stale` stays
   true. Two things the banner cannot do without a new `/v1/me` field, **owner choice, recommended
   no:** name the unavailable pick (only the default's label is served), and warn a person whose
   pick is stale when there is no usable node default (`primaryAgent` is then absent, PA-R9).
7. **No node default, and an assistant missing from the agent list.** Locked 1 settles the first:
   today's list. **Recommended** for the gaps: the section says "None set, the app opens your agent
   list" and still offers a pick; Home waits for the agent list, and if it fails or does not hold
   `primaryAgent.agentUrn`, opens as with no assistant (PA-R303, PA-R331).
8. **How child state updates show while a child runs.** PA3 emits card updates on the asking run,
   often after it has ended, and the app reads a finished run's events only once
   (`WorkspaceChatContext.tsx:433-449`); the report turn is a new run the app did not start.
   **Recommended:** while the thread is open and any child is `queued`, `running` or `waiting`,
   re-read `GET /v1/workspaces/{id}/threads/{thread}` and the run list every 10 seconds and on
   window focus, stopping when all children have ended; the card shows the `children` state of the
   same `threadId` when that differs; the report appears through the existing history reload. A
   push stream would be new protocol and is not recommended.
9. **How much of a report to show.** The report's text is the `<vam:report ...>` fence (PA-R226).
   **Recommended:** show the whole text as plain text in the labelled bubble (PA-R318, PA-R319),
   no parsing or folding in PA4; folding to the header line can come later.
10. **Badge tooltip and schedule threads.** The design names one badge text, which PA-R316 uses.
    **Recommended:** add `startedBy.label` as the badge's tooltip (one requirement once approved);
    no badge for `origin.kind: schedule` in PA4.
11. **Add a small PR test workflow to Squrell-App?** **Recommended: yes, owner choice** (it costs
    Actions minutes if the repository is private): one workflow on pull requests running
    `yarn test` and the Desktop Web Playwright project, landed as its own PR before PA4's first
    wave, so PA4's proofs run in CI instead of only in the build thread.
12. **Sidebar.** **Recommended:** no sidebar change in PA4 (no assistant tag, no sub-agent thread
    marker), keeping the scope to the design's list.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-02 | all | draft | — | #283 | First draft from the approved design and PA1 to PA3 specs; revised after review (compound requirements split into PA-R325 to PA-R334, assumptions marked); 12 open questions. |
| 2026-12-02 | PA-R312, PA-R335 to PA-R340 | B | Roshan | #283 | All twelve recommendations taken; wording, card tap, banner dismissal, refresh, tooltip and none-set text become requirements; build split into two groups around PA3. |
