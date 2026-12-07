---
feature: ask-colleague
code: AC
lane: feat/ask-colleague
phase: AC0
title: Display names
status: approved
approved_by: Roshan
approved_at: 2026-12-05
design: design/ask-colleague.md (sections 3 users row, 4 "person", 5, 6 "Names can't impersonate", 8 proto row, 9 row AC0, 10 decisions 2 and 4)
tracker: .cursor/workstreams/ask-colleague.md (made at /build)
new_routes:
  - PUT /v1/me/display-name                       # owner-approved, design section 5
  - PUT /v1/users/{id}/display-name               # owner-approved, design section 5
changed_routes:
  - POST /v1/login                                # answer adds displayName
  - POST /v1/login/refresh                        # same answer struct as login (login.rs:29-54)
  - GET /v1/me                                    # adds displayName
  - GET /v1/users                                 # users[].displayName
  - POST /v1/users                                # request takes displayName; user.displayName
  - POST /v1/users/{id}/deactivate                # user.displayName (UserAccount)
  - POST /v1/users/{id}/password                  # user.displayName (UserAccount)
  - POST /v1/me/password                          # user.displayName (UserAccount)
  - GET /v1/access-requests                       # requests[].label (Q1)
  - GET /v1/me/access                             # requests[].label (Q1)
  - POST /v1/agents/{urn}/access                  # request.label (Q1)
  - POST /v1/access-requests/{id}/decide          # request.label (Q1)
  - POST /v1/agents/{urn}/access/{userId}/revoke  # request.label (Q1)
  - GET /v1/agents/{urn}/admins                   # admins[].label (Q1)
  - PUT /v1/agents/{urn}/admins                   # admins[].label (Q1)
  - GET /v1/agents                                # records[].owner, only if Q2 is answered as recommended
  - GET /v1/agents/{urn}                          # owner, only if Q2 is answered as recommended
  - GET /v1/playbooks                             # records[].owner, only if Q2 is answered as recommended
  - GET /v1/skills                                # records[].owner, only if Q2 is answered as recommended
  - GET /v1/skills/packages and its reads         # package(s).owner, only if Q2 is answered as recommended
locked_decisions_relied_on:
  - Design decision 2 (owner, 2026-12-05): display names with two routes, and the proto changes in design section 8, are approved.
  - Design decision 4: both the person and an admin may set a display name.
  - Design section 3: display_name is TEXT NULL, 1 to 64 chars, trimmed, no control characters, may not equal another user's username, not unique; NULL shows the username. Rows keep ids; names are looked up when read.
  - Design section 5: the server sends the name with every person it returns; no batch lookup route.
  - Usernames are unique ignoring ASCII letter case (user-identity decision 16; users.rs:416-424, :490-517).
  - An App key reaches only the routes on its allowlist; everything else is 403 before the handler (api/auth.rs:156, :325-340).
  - PA2: `author.kind: you` keeps the fixed label `You` (PA2 owner decision 3); origin kinds stay person, schedule, sub_agent.
---

# AC0: Display names

Notes: line numbers are `feat/ask-colleague` at `42ae776` (equal to `main`). Refusal codes are
message prefixes in the existing error envelope, as in PA1 (`space_agent_mismatch:`). The open
questions at the end carry a recommended answer; requirements that depend on one say so.

## Intent

Each user can have a display name, set by themselves or by an org admin. vamd returns it on
the user's own identity, the login answer and the admin users list, and fills the name next to
every person field the API already returns, so the app never has to look a name up.

## Out of scope

- `GET /v1/people`, `mentions`, the `requests` table, `ask_person`, `request_reply`,
  `request_decline`, the request thread, fences and the `vam.request` card (AC1, AC2).
- Notification kinds `request.received`, `request.replied`, `request.declined`, and read-time
  title rendering (AC1, AC2). Existing notification titles are not changed (Q4).
- `author.kind: person` (AC2) and `origin.kind: request` with `fromUser` (AC1). Thread `author`
  and `origin` get no new key in AC0: today they carry no user id to fill (`author` is
  `{kind: you, label: "You"}` or `your_agent` with an agent, api/threads.rs:188-190,
  delegation/report.rs:1181, :1225; `origin` is `{kind}` plus `startedBy` an agent, delegation.rs:1890-1920).
  See Q3.
- Neutralising names in fences and cards, and showing the username beside the name on request
  cards (AC1; design section 6).
- Any Squrell App screen: header, Profile edit, org users, access requests, marketplace owners
  (AC3a).
- Renaming usernames over HTTP (still offline only, `vamd --rename-user`, users.rs:1154-1160).
- A batch name lookup route (design section 5).
- `vam access` CLI output and any CLI beyond the three `vam users` changes in design section 5.

## Requirements

**AC-R1** WHEN vamd starts on a database that does not yet have the column THE SYSTEM SHALL add
`users.display_name` as a nullable TEXT column, in the same way as the primary-agent columns
(users.rs:1384-1395), so every existing user reads as NULL.
Proves: Unproven (start-up migration with no route of its own; unit test:
vam-orchestrator::users::display_name_column_added_and_reads_null)
Status: pending

**AC-R2** WHEN a display name is written by any path (`PUT /v1/me/display-name`,
`PUT /v1/users/{id}/display-name`, `POST /v1/users`) THE SYSTEM SHALL trim leading and trailing
white space, store NULL when nothing is left (an absent `displayName` reads as empty, as with
`PUT /v1/me/primary-agent`), and otherwise refuse with 400 `display_name_invalid:` and store
nothing when the name is longer than 64 characters (Unicode scalar values, as usernames count,
users.rs:1491-1495) or holds a control character (Unicode category Cc), a bidi control (U+202A to U+202E, U+2066 to
U+2069, U+200E, U+200F, U+061C) or a zero-width character (U+200B, U+2060, U+FEFF); the joiners
U+200C and U+200D are allowed (Q8, Roshan 2026-12-07).
Proves: a-display-name-that-breaks-the-rules-is-refused
Contract: PUT /v1/me/display-name, PUT /v1/users/{id}/display-name, POST /v1/users; 400 `display_name_invalid:`
Status: pending

**AC-R3** WHEN a trimmed display name equals the username of any other `users` row, ignoring
ASCII letter case exactly as usernames are matched (`COLLATE NOCASE`, users.rs:416-424), and
counting deactivated, seeded (`operator`, `local`) and `marketplace:<id>` rows
(marketplace/installs.rs:402-414), THE SYSTEM SHALL refuse it with 400 `display_name_invalid:`
and store nothing; a name equal to the user's own username, or to another user's display name,
is accepted.
Proves: a-display-name-that-breaks-the-rules-is-refused
Contract: PUT /v1/me/display-name, PUT /v1/users/{id}/display-name, POST /v1/users; 400 `display_name_invalid:`
Status: pending

**AC-R4** WHEN an authenticated caller whose principal has a user row sends
`PUT /v1/me/display-name {displayName}` with an `Idempotency-Key` THE SYSTEM SHALL apply AC-R2
and AC-R3, store the result on the caller's own row, and answer 200 with `{user}` (UserAccount,
Q6). A session and a personal API key may both call it, with no extra scope, as with
`PUT /v1/me/primary-agent` (api/me.rs:189-209).
Proves: a-member-sets-their-display-name-and-sees-it-everywhere-they-appear
Contract: PUT /v1/me/display-name, 200 response
Status: pending

**AC-R5** WHEN `PUT /v1/me/display-name` comes without an `Idempotency-Key`, or from a principal
with no user row, or from an App key, THE SYSTEM SHALL answer 400, 403 or 403 respectively and
change nothing (the App key refusal is the existing narrowing layer, api/auth.rs:325-340).
Proves: a-member-sets-their-display-name-and-sees-it-everywhere-they-appear (missing key);
Unproven for the no-user-row and App key cases (the e2e world has no principal without a user
row and no App key fixture; unit test:
vam-orchestrator::api::auth::tests::an_app_key_cannot_set_a_display_name)
Contract: PUT /v1/me/display-name, 400 and 403
Status: pending

**AC-R6** WHEN a caller with `users:admin` sends `PUT /v1/users/{id}/display-name {displayName}`
with an `Idempotency-Key` THE SYSTEM SHALL find the user by immutable `user_id` only, as the
other `/v1/users/{id}/…` routes do (users.rs:1291-1300), apply AC-R2 and AC-R3 against that
user, store the result, and answer 200 with `{user}`; a deactivated user may be named (Q7).
Proves: an-org-admin-names-a-user-and-creates-one-with-a-name
Contract: PUT /v1/users/{id}/display-name, 200 response
Status: pending

**AC-R7** WHEN `PUT /v1/users/{id}/display-name` comes from a caller without `users:admin`
THE SYSTEM SHALL answer 403; for an unknown id or a `marketplace:<id>` row, 404; for the
`operator` row, 403 as the other users:admin routes do (users.rs:334-341, Q7); without an
`Idempotency-Key`, 400; and change nothing in each case.
Proves: an-org-admin-names-a-user-and-creates-one-with-a-name
Contract: PUT /v1/users/{id}/display-name, 400, 403 and 404
Status: pending

**AC-R8** WHEN `POST /v1/users` carries a `displayName` THE SYSTEM SHALL apply AC-R2 and AC-R3
(against every existing user) and store it on the new row in the same write; an invalid name is
400 `display_name_invalid:` and creates no user; an absent or empty one leaves the column NULL.
Proves: an-org-admin-names-a-user-and-creates-one-with-a-name
Contract: POST /v1/users, `CreateUserRequest.displayName`
Status: pending

**AC-R9** WHEN a new username, from `POST /v1/users` or the offline `vamd --rename-user`, equals
another user's display name ignoring ASCII letter case THE SYSTEM SHALL refuse it with 409
`username_matches_display_name:` and create or rename nothing (only if Q5 is answered as
recommended).
Proves: an-org-admin-names-a-user-and-creates-one-with-a-name (create); Unproven for the
offline rename, which has no HTTP path (unit test:
vam-orchestrator::users::rename_to_another_users_display_name_is_refused)
Contract: POST /v1/users, 409
Status: pending

**AC-R10** WHEN any route returns a `UserAccount` (`GET /v1/users`, `POST /v1/users`,
`POST /v1/users/{id}/deactivate`, `POST /v1/users/{id}/password`, `POST /v1/me/password`, the two
new PUTs; all built by `user_account`, api/users_admin.rs:31-43) or `GET /v1/me` answers
(api/me.rs:59-75) THE SYSTEM SHALL include `displayName` when the user has one and leave it out
when NULL; a principal with no user row has none.
Proves: a-member-sets-their-display-name-and-sees-it-everywhere-they-appear,
an-org-admin-names-a-user-and-creates-one-with-a-name
Contract: GET /v1/me (`GetMeResponse.displayName`); `UserAccount.displayName` on the listed routes
Status: pending

**AC-R11** WHEN `POST /v1/login` or `POST /v1/login/refresh` issues a session THE SYSTEM SHALL
add `displayName` to the answer (api/login.rs:29-54), left out when NULL.
Proves: a-member-sets-their-display-name-and-sees-it-everywhere-they-appear
Contract: POST /v1/login, POST /v1/login/refresh, 200 response (`LoginResponse.displayName`)
Status: pending

**AC-R12** WHEN an access request is returned (`request_json`, api/agent_access.rs:796-823, used by
the five access-request routes in `changed_routes`) or an agent admin list is returned
(`admins_json`, api/agent_access.rs:535-553) THE SYSTEM SHALL add `label` beside the existing
`userId` and `username`: the user's display name, else their username, left out exactly when
`username` is (no user row), so each entry carries the `{userId, label, username}` person
(Q1). `decidedBy`, `addedBy` and `updatedBy` stay plain ids.
Proves: an-access-request-shows-the-requesters-display-name
Contract: GET /v1/access-requests, GET /v1/me/access, POST /v1/agents/{urn}/access,
POST /v1/access-requests/{id}/decide, POST /v1/agents/{urn}/access/{userId}/revoke (`AccessRequest.label`);
GET and PUT /v1/agents/{urn}/admins (`AgentAdmin.label`)
Status: pending

**AC-R13** WHEN a catalog record that carries `ownerUserId` today is returned (`AgentRecord`,
`GetAgentResponse`, `PlaybookRecord`, `SkillRecord`, `SkillPackageRecord`) and the owner is a
user row that is not a `marketplace:<id>` row THE SYSTEM SHALL add `owner` as a person
`{userId, label, username}` beside `ownerUserId`, and leave it out otherwise (only if Q2 is
answered as recommended).
Proves: a-catalog-agent-shows-its-owners-display-name
Contract: GET /v1/agents, GET /v1/agents/{urn}, GET /v1/playbooks, GET /v1/skills, skill package reads (`owner`, Person)
Status: pending

**AC-R14** WHEN a display name is set, changed or cleared THE SYSTEM SHALL return the new value
(or the username after a clear) on the next read of every field in AC-R10 to AC-R13, reading
names from `users` when each response is built and never copying them into another row.
Proves: an-access-request-shows-the-requesters-display-name,
a-member-sets-their-display-name-and-sees-it-everywhere-they-appear
Contract: the fields of AC-R10 to AC-R13
Status: pending

**AC-R15** WHEN an org admin runs `vam users create … --display-name <name>` THE SYSTEM SHALL send
it as `displayName` on `POST /v1/users`, and WHEN they run `vam users ls` THE SYSTEM SHALL print a
NAME column holding each user's display name, blank when none (crates/vam-cli/src/cmd/users.rs:9-23,
:69-95; the design's `vam users list` is the existing `ls`).
Proves: an-org-admin-names-users-from-the-cli
Status: pending

**AC-R16** WHEN an org admin runs `vam users set-name <user-id> <name>` THE SYSTEM SHALL call
`PUT /v1/users/{id}/display-name` with a fresh `Idempotency-Key` and print the user, an empty
`<name>` clearing the name, and print the server's `display_name_invalid:` message on a 400.
Proves: an-org-admin-names-users-from-the-cli
Status: pending

**AC-R17** WHEN the AC0 release PR is opened THE SYSTEM SHALL document in `docs/api/openapi.yaml` the two new
routes (scopes, `Idempotency-Key`, 400 `display_name_invalid:`, 403, 404), `displayName` on
`UserAccount`, `GetMeResponse`, `CreateUserRequest` and `LoginResponse`, `label` on
`AccessRequest` and `AgentAdmin`, and a shared `Person` component `{userId, label, username}`
(all three required) that AC1 and AC2 reuse and that AC-R13 uses if Q2 is answered as
recommended; regenerate the TypeScript SDK types; and update
`e2e/docs-features.yaml` (entries `users-and-roles-deactivate-password-reset-publish` and
`login-refresh-logout-who-am-i`) and the `getting-started/users-and-roles` page.
Proves: Unproven (a docs and contract check, read in review: no CI check compares responses with openapi.yaml; `npm run check:gen`,
.github/workflows/rust.yml:258, only keeps sdk/typescript/src/generated/openapi.d.ts in step
with the file)
Contract: docs/api/openapi.yaml
Status: pending

**AC-R18** WHEN the AC0 release PR is opened THE SYSTEM SHALL add, with new field numbers only,
`display_name` to `UserAccount`, `CreateUserRequest` and `GetMeResponse`
(proto/vam/v1/orchestrator.proto:674-698, :746-767), the request messages
`PutMyDisplayNameRequest` and `PutUserDisplayNameRequest` (plus the messages Q2 and Q6 need, if
answered as recommended), and regenerate the descriptor baseline with
`cargo run -p vam-spec --example generate_baseline` (copies `vam_descriptor.bin` into
proto/vam/v1/baseline/, crates/vam-spec/examples/generate_baseline.rs:44-47), so the
compatibility test still passes. The login answer is not a proto message (Q9).
Proves: Unproven (unit test: vam-spec::conformance::test_protocol_compatibility, which fails if a
baseline message or field is removed or changes kind)
Contract: proto/vam/v1/orchestrator.proto; proto/vam/v1/baseline/vam_descriptor.bin
Status: pending

## Scenarios to add (pending)

- `a-member-sets-their-display-name-and-sees-it-everywhere-they-appear`: given a member; when
  the member puts a display name with surrounding spaces; then `PUT` answers the trimmed name,
  `GET /v1/me` and a fresh login show `displayName`, a put of `""` clears it and both leave
  `displayName` out, and a put without an `Idempotency-Key` is 400 and changes nothing.
- `a-display-name-that-breaks-the-rules-is-refused`: given two members `ada` and `bob`; when
  `bob` puts a 65-character name, a name with a tab inside, and `ADA`; then each is 400
  `display_name_invalid:` and `bob` has no display name; and when `bob` puts `bob` and then the
  same display name `ada` already holds; then both are 200.
- `an-org-admin-names-a-user-and-creates-one-with-a-name`: given an org admin and a member;
  when the admin creates a user with `displayName` and names the member; then `GET /v1/users`
  shows both names, the member calling the admin route gets 403, an unknown id and a
  `marketplace:` row get 404, the `operator` row gets 403, a put without an `Idempotency-Key` is
  400, a with an invalid name is 400 and creates no user, and (Q5) a create whose username
  equals an existing display name is 409.
- `an-access-request-shows-the-requesters-display-name`: given an agent that needs approval, its
  admin, and a member with a display name; when the member requests access; then the admin's
  `GET /v1/access-requests` entry has the member's `userId`, `username` and `label` equal to the
  display name; and after the member clears the name the same read shows `label` equal to the
  username.
- `an-org-admin-names-users-from-the-cli`: given an org admin; when they run
  `vam users create --display-name "Ada L"` and `vam users set-name <id> "Ada Lovelace"`; then
  `vam users ls` shows a NAME column with `Ada Lovelace`, and `set-name <id> ""` clears it.
- `a-catalog-agent-shows-its-owners-display-name` (only if Q2 is answered as recommended):
  given a publisher with a display name who releases an agent; when a member lists agents and
  reads the agent; then both show `owner` with the publisher's `userId`, `label` and `username`;
  and a marketplace-installed agent shows no `owner`.

Existing scenarios that must stay green: `new-user-gets-a-generated-id-it-cannot-choose`,
`email-username-signs-in-in-any-letter-case`,
`a-member-sets-their-assistant-and-sees-it-on-their-identity`,
`an-access-request-notifies-the-agents-admins-and-the-decision-notifies-the-member`,
`an-agent-admin-names-other-admins-from-the-cli`.

## Open questions for the owner

1. **Shape of the person on access requests and agent admins.** Both already carry a flat
   `userId` and `username` (api/agent_access.rs:535-553, :796-823). Recommended: add a flat
   `label` beside them (additive; the app type at agentAccess.ts:48-49 is already flat), rather
   than a nested `person` object that repeats both. Include the agent admin list, which shows
   the same people. Leave `decidedBy`, `addedBy` and `updatedBy` as ids; the app does not show
   them.
2. **What "marketplace owners" means, and the proto list.** VAM returns `ownerUserId` on
   `AgentRecord`, `GetAgentResponse`, `PlaybookRecord`, `SkillRecord` and `SkillPackageRecord`
   (orchestrator.proto:267-519), all proto messages; `PolicyRecord` has no owner at all
   (orchestrator.proto:293-305), though the app's `MarketplacePolicyDetailView.tsx` is the
   place the design names. Recommended: add `owner` (a proto `Person` message) to the five
   records that already carry `ownerUserId`, left out for `marketplace:<id>` owners, and add
   nothing to `PolicyRecord` in AC0. This needs proto messages that design section 8 does not
   list, so it needs your approval; the alternative is to leave catalog owners to a later phase.
3. **Thread `author` and `origin` in AC0.** This narrows the design's AC0 row. Recommended:
   nothing changes in AC0. No existing
   author or origin carries a user id (`you` is the reader; `your_agent` and `startedBy` are
   agents), so there is nothing to fill; the person fields arrive with `origin.kind: request`
   (AC1) and `author.kind: person` (AC2), using the `Person` component from AC-R17.
4. **Notifications.** This also narrows the design's AC0 row. The design's section 5 table lists notifications, but no existing
   notification returns a person field; `access.requested` puts the requester's username into
   its stored title, which can go to Slack, on purpose as host-owned text (notifications.rs:191,
   :696-700). Recommended: leave existing titles unchanged in AC0; names in notifications come
   with AC1's read-time rendering.
5. **A new username equal to an existing display name.** The design is silent. Recommended:
   refuse the create (and the offline rename) with 409 `username_matches_display_name:`, so the
   rule "a display name never equals another user's username" always holds (AC-R9). The other
   choices are to allow it and keep the name (the rule can then break), or to clear the other
   user's name silently.
6. **What the two PUTs answer.** The design gives only the request. Recommended: `{user}` with
   a `UserAccount`, as the password routes do (api/me.rs:175-179). That needs two response
   messages, or reuse of an existing `{user}` message; the design approves only the two request
   messages. Recommended: two new response messages, `PutMyDisplayNameResponse` and
   `PutUserDisplayNameResponse`.
7. **Who may be named by an admin.** Recommended: deactivated users yes (password reset allows
   them too, users.rs:1291-1300); the `operator` row no, 403, as every other users:admin route;
   `marketplace:<id>` rows 404, since they are not people and `GET /v1/users` hides them
   (users.rs:1139-1153). The operator may still set their own name through `/v1/me`.
8. **Format characters.** The design says "no control characters" (Cc). Bidirectional overrides
   and isolates (U+202A to U+202E, U+2066 to U+2069) and zero-width characters are format
   characters (Cf) that can make a name look like another. Recommended: refuse those too, with
   the same 400. If you prefer the design as written, AC-R2 keeps Cc only.
9. **The login answer is not a proto message.** Design section 8 lists it under proto changes,
   but the answer is a Rust struct in api/login.rs:29-41. Recommended: add `displayName` to that
   struct and to the OpenAPI `LoginResponse` only, with no new proto message.
10. **A member CLI.** The design gives admins `vam users set-name` and no member command.
    Recommended: no member CLI in AC0; members set their name in the app (AC3a) or with the
    route.
11. **How "equals another user's username" is matched (AC-R3).** The design says only "may
    not equal". Recommended: ignore letter case, as logins do; count deactivated, seeded and
    `marketplace:` rows too; allow a name equal to your own username.
12. **Extra routes that return a user.** Deactivate, the two password routes and
    `/v1/login/refresh` return the same user shape as the routes the design names, so they gain
    `displayName` too (AC-R10, AC-R11). Recommended: yes, one shape everywhere.

## Owner decisions (Roshan, 2026-12-05)

Roshan approved the spec on 2026-12-05. Q1 and Q3 to Q12 take the recommended answers. On
2026-12-07 he answered Q2 yes: catalog records gain `owner` as a proto `Person` (AC-R13 and
`a-catalog-agent-shows-its-owners-display-name` are in AC0). Marketplace installs, owned by
`marketplace:<id>`, carry no `owner`; the app names them from the existing `origin`.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | AC-R13, AC-R18 | B | Roshan | direct commit | Q2 yes: `Person` proto message and `owner` on AgentRecord, GetAgentResponse, PlaybookRecord, SkillRecord, SkillPackageRecord (beyond design section 8). |
| 2026-12-07 | AC-R2 | B | Roshan | direct commit | Q8 exact set: refuse Cc, bidi controls and zero-width U+200B, U+2060, U+FEFF; allow joiners U+200C, U+200D (decision card). |
| 2026-12-07 | AC-R13 | A | orchestrator | direct commit | Route is `/v1/skills/packages`, not `/v1/skill-packages`. `owner` is filled on the listed reads only (Contract line), not on publish or release answers. |
| 2026-12-07 | AC-R17 | A | orchestrator | direct commit | OpenAPI has no `PlaybookRecord` or `GET /v1/playbooks`; `owner` on playbooks ships in code, its OpenAPI entry is later (tracker). |
