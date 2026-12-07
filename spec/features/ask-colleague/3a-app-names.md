---
feature: ask-colleague
code: AC
lane: feat/ask-colleague
phase: AC3a
title: App names
status: approved
approved_by: coordinator for Roshan (fast-track)
approved_at: 2026-12-07
design: design/ask-colleague.md (sections 4 "person", 5, 6 "Names can't impersonate", 9 row AC3a, 10 decisions 2 and 4)
tracker: .cursor/workstreams/ask-colleague.md (AC3a section made at /build)
new_routes: none     # AC3a adds no vamd route, field or protocol
changed_routes: none # it reads only the JSON AC0 froze (spec/features/ask-colleague/0-display-names.md)
repos:
  - Squrell-App   # all code and tests
  - VAM           # this spec only
locked_decisions_relied_on:
  - A person is `{userId, label, username}`; `label` is the display name, else the username (design section 4; tracker locked 4).
  - The server fills every person it returns; the app never looks a name up and there is no batch lookup route (design section 5; locked 3).
  - Both the person and an org admin may set a display name, each PUT needs an `Idempotency-Key`, empty clears (design section 10 decisions 2 and 4; locked 2).
  - Both PUTs answer `{user}` (UserAccount); a NULL name leaves `displayName` out (AC0 Q6, AC-R10; locked 10).
  - Display name rules and the refusal `display_name_invalid:` (400) are the server's (AC-R2, AC-R3; locked 1); a new username equal to a display name is 409 `username_matches_display_name:` (AC-R9; locked 9).
  - The admin route refuses the `operator` row (403) and allows deactivated users (AC-R7; locked 11).
  - Access requests and agent admins carry a flat `label` beside `userId` and `username` (AC-R12; locked 5).
  - Catalog records gain `owner` (Person) except for `marketplace:<id>` owners, which the app names from the existing `origin`; `PolicyRecord` gets nothing (AC-R13; AC0 Q2; locked 6).
  - The username stays as a small second line where two people could share a name (design section 5).
  - App tests run in the Squrell-App PR test workflow (`.github/workflows/pr-tests.yml`; PA4 owner decision 11).
---

# AC3a: App names

Notes:

- **Depends on AC0's JSON, not its build.** The app reads only what AC0 specifies (approved
  2026-12-05, Q2 2026-12-07). Scenarios run against a mocked vamd, so AC3a can build in parallel
  with AC0; one pass against the lane's real vamd closes the phase.
- **How proofs run.** `yarn test` (vitest) and `yarn test:e2e --project='Desktop Web'
  e2e/display-names.spec.ts` (Playwright against `yarn dev`, vamd mocked), plus `cargo test` in
  `src-tauri` for AC-R101. CI runs them once the new spec is added to `E2E_SPECS` in
  `.github/workflows/pr-tests.yml:26-29`.
- **Scenario names.** App scenarios are Playwright test titles in a new file
  `e2e/display-names.spec.ts`, with a new stateful mock `e2e/fixtures/displayNamesMock.ts` in the
  style of `e2e/fixtures/myAssistantMock.ts` (answers 404 to any vamd path not on its allowlist and
  records it). Requirement ids never appear in test or fixture files.
- File and line references are Squrell-App `main` at `7b3b53c` unless they name VAM.

## Intent

Everywhere the app shows a person (the header, the Profile page, the org users screens, access
requests and marketplace owners) it shows their display name, with the username as a small
second line where names could clash. A member sets their own name on the Profile page, and an org
admin names users when creating or inspecting them. The app reads names only from what vamd
already sends.

## Out of scope

- Any vamd change (AC0 owns the routes and fields).
- The @ picker, chips, the `vam.request` card, the "Request from …" badge, "From …" bubbles and the
  request notification kinds (AC3b).
- Thread `author` and `origin` names (none carry a person until AC1 and AC2; locked 7).
- Agent admin lists: AC0 adds `label` to `GET /v1/agents/{urn}/admins`, but the app never calls it
  (no `/admins` call in `src/`); nothing to show.
- New owner lines where none is shown today (for example `MarketplacePlaybooksView.tsx`, which
  uses `ownerUserId` only for the "created" filter, `:133-138`), and policy owners for members
  (`PolicyRecord` has no owner; Q5).
- Notifications drawer text (titles are unchanged, AC0 Q4).

## Explicitly later

- A marketplace display name on `CatalogOrigin.origin` (a VAM change, not in AC0; Q4). The app
  maps `squrell` to "Squrell" and shows other ids as served.
- Mobile (Maestro) flows; the same components serve them.

## Requirements

### Reading names

**AC-R100** WHEN the app reads `GET /v1/me` THE SYSTEM SHALL keep `displayName` on the stored
identity (`MeInfo`, `src/types/vam.ts:32-49`; today `normalizeMePayload`, `:333-385`, drops it),
treat an absent or blank value in a live answer as none even when the saved identity had one, and
keep a `displayName` from the login answer (`:643-646`) until `/v1/me` answers.
Proves: Unproven (unit tests: src/types/vam.me.test.ts::keeps displayName from /v1/me;
src/types/vam.me.test.ts::a live /v1/me without displayName clears the saved one)
Contract: GET /v1/me `displayName` (AC-R10); POST /v1/login `displayName` (AC-R11)
Status: pending

**AC-R101** WHEN the app runs as the desktop (Tauri) build THE SYSTEM SHALL carry `displayName`
through `MeInfo` and `LoginSession` (`src-tauri/src/vamd.rs:37-61`, `:464-476`, which drop it
today) and send the two PUTs through new commands `put_my_display_name` and
`put_user_display_name` with the caller's `Idempotency-Key`, beside `put_my_primary_agent`
(`src-tauri/src/lib.rs:869`, `vamd.rs:761`).
Proves: Unproven (unit tests: src-tauri/src/vamd.rs::me_info_keeps_display_name;
src-tauri/src/vamd.rs::put_display_name_commands_send_the_idempotency_key_and_path)
Contract: GET /v1/me; POST /v1/login; PUT /v1/me/display-name; PUT /v1/users/{id}/display-name
Status: pending

**AC-R102** WHEN the app names a person THE SYSTEM SHALL use one rule: the served `label`, else
the trimmed `displayName`, else `username`, else `userId`; and show it as plain text (never
markdown or HTML), truncated with the full name in a tooltip.
Proves: Unproven (unit test: src/types/person.test.ts::label falls back from label to displayName to username to userId)
Contract: Person `label`; `displayName`
Status: pending

### Header and Profile

**AC-R103** WHEN the header shows the signed-in person THE SYSTEM SHALL show their name
(AC-R102) in the profile pill and at the top of the profile menu, and their username as the
menu's second line (today `DashboardHeader.tsx:76-85` shows the username and a made-up
`<username>@squrell.ai` address; Q3). The Delete account dialog (`DashboardHeader.tsx:491`, which
passes `displayEmail`) SHALL show the real username in place of that made-up address.
Proves: the-header-and-profile-show-the-display-name; Unproven (unit test:
src/components/dashboard/DashboardHeader.test.tsx::shows the display name with the username under it)
Contract: GET /v1/me `displayName`, `username`
Status: pending

**AC-R104** WHEN the Profile page opens THE SYSTEM SHALL show the name (AC-R102) in the identity
summary (`ProfilePage.tsx:189-192`) and, in Account details (`:211-245`), a "Display name" row
with the current value or "Not set", an Edit control, and the Username row unchanged.
Proves: the-header-and-profile-show-the-display-name
Contract: GET /v1/me `displayName`
Status: pending

**AC-R105** WHEN the person saves a display name THE SYSTEM SHALL send `PUT /v1/me/display-name`
with `{displayName}` trimmed and a new `Idempotency-Key` for each save; saving an empty field
clears the name. The field accepts at most 64 characters; every other rule is left to the server.
Proves: a-member-sets-and-clears-their-display-name
Contract: PUT /v1/me/display-name (PutMyDisplayNameRequest, Idempotency-Key)
Status: pending

**AC-R106** WHEN `PUT /v1/me/display-name` answers 200 THE SYSTEM SHALL store `user.displayName`
from the answer (absent meaning none) on the identity through `persistCurrentUser`
(`src/types/vam.ts:847`), so the Profile page and the header show it without a reload.
Proves: a-member-sets-and-clears-their-display-name
Contract: PUT /v1/me/display-name, 200 `{user}` (UserAccount)
Status: pending

**AC-R107** WHEN `PUT /v1/me/display-name` answers 400 with `display_name_invalid:` THE SYSTEM
SHALL show the server's message after that prefix under the field; on any other error it SHALL
show "Could not save your name. Try again."; in both cases the shown and stored name stay as
they were.
Proves: a-refused-display-name-is-explained
Contract: PUT /v1/me/display-name, 400 `display_name_invalid:`
Status: pending

### Org users

**AC-R108** WHEN the org users list shows a user THE SYSTEM SHALL keep `displayName` from the
`UserAccount` (`parseUserAccount`, `src/services/userAdmin.ts:99-115`, drops it today), show the
name (AC-R102) as the row title (`UsersList.tsx:696`, now `user.username`) and in the inspector heading
(`UserInspector.tsx:281-286`), with the username as a second line when a display name is set;
the search (`userAdminView.ts:74-89`) also matches the display name and the "User" sort orders by
the shown name.
Proves: an-org-admin-names-users; Unproven (unit test:
src/components/org/userAdminView.test.ts::search matches the display name and sort uses the shown name)
Contract: GET /v1/users `users[].displayName` (UserAccount)
Status: pending

**AC-R109** WHEN an org admin creates a user THE SYSTEM SHALL offer an optional "Display name"
field in the create dialog (`CreateUserDialog.tsx:36-61`) and send it as `displayName` on
`POST /v1/users` only when it is not blank (`createUser`, `userAdmin.ts:182-196`); a 400
`display_name_invalid:` shows under that field and a 409 `username_matches_display_name:` under
the username field, with the dialog kept open and no user added to the list.
Proves: an-org-admin-names-users
Contract: POST /v1/users `CreateUserRequest.displayName`; 400 `display_name_invalid:`; 409 `username_matches_display_name:`
Status: pending

**AC-R110** WHEN an org admin opens a user in the inspector that is not the `operator` row
(`isOperator`, `userAdminView.ts:221`) THE SYSTEM SHALL offer "Edit name", send
`PUT /v1/users/{id}/display-name` with `{displayName}` and a new `Idempotency-Key` (empty clears),
replace the user in the list from the `{user}` answer, and show a 400 `display_name_invalid:`
message as AC-R107 does; a deactivated user may be named.
Proves: an-org-admin-names-users
Contract: PUT /v1/users/{id}/display-name, 200 `{user}`, 400
Status: pending

### Access requests

**AC-R111** WHEN the access review queue shows a request THE SYSTEM SHALL keep `label` from the
request (`parseAccessRequest`, `src/types/agentAccess.ts:129-144`; type `:44-56`) and show
"Requested by <name>" (AC-R102) with the username beside it when it differs from the name, and
use the same name in the Approve, Deny and Revoke button labels (today `row.username ?? row.userId`,
`AccessReviewQueue.tsx:134`, `:207-228`).
Proves: an-access-request-shows-the-requesters-name; Unproven (unit test:
src/types/agentAccess.test.ts::parseAccessRequest keeps label)
Contract: GET /v1/access-requests `requests[].label` (AccessRequest)
Status: pending

### Marketplace owners

**AC-R112** WHEN a Marketplace agent's owner line shows (detail view "by …",
`MarketplaceAgentDetailView.tsx:489`, `:1775-1781`; preview drawer, `MarketplaceAgentPreviewDrawer.tsx:127-130`)
THE SYSTEM SHALL show `owner.label` from `GET /v1/agents` or `GET /v1/agents/{urn}`; for a row
with `origin.marketplace` it SHALL show "from <origin.marketplace>" as served, with `squrell`
mapped in the app to "Squrell" (Q4); with neither it SHALL
show no owner line; it never shows a raw `ownerUserId` (today `MarketplaceAgentsList.tsx:166`
copies it into `publisher`).
Proves: marketplace-owner-lines-show-names-not-ids
Contract: AgentRecord / GetAgentResponse `owner` (Person); CatalogOrigin `marketplace`
Status: pending

**AC-R113** WHEN a Marketplace skill's owner line shows (`MarketplaceSkillDetailView.tsx:790-795`,
fed by `MarketplaceSkillsList.tsx:149-155`) THE SYSTEM SHALL show `owner.label`, else
"from <origin.marketplace>", else the existing "Squrell Platform" or "Workspace Node" text, and
never a raw `ownerUserId`. The app's `origin` type (`src/types/vam.ts:1231-1237`, `marketplaceId`,
`listingSlug`) SHALL read VAM's keys (`marketplace`, `listing`, `ref`, `commit`, `packageDigest`).
Proves: marketplace-owner-lines-show-names-not-ids
Contract: SkillRecord / SkillPackageRecord `owner` (Person); CatalogOrigin
Status: pending

**AC-R114** WHEN the app decides whether the person owns an artifact ("created" filters, edit and
release rights: `isCreatedByCurrentUser`, `src/types/vam.ts:2837-2952`; callers such as
`MarketplaceAgentsList.tsx:321-325`, `MarketplaceSkillsList.tsx:429`) THE SYSTEM SHALL keep using
`ownerUserId` (or `owner.userId`), never the shown name.
Proves: marketplace-owner-lines-show-names-not-ids (the "created" filter step); Unproven (unit test:
src/components/marketplace/MarketplaceAgentsList.access.test.tsx::the created filter matches the owner id, not the owner label)
Contract: `ownerUserId`; Person `userId`
Status: pending

**AC-R115** WHEN an org admin opens the policy detail owner line or the reassign list
(`MarketplacePolicyDetailView.tsx:158-163`, `:838`, `:937`, `:1010`) THE SYSTEM SHALL show the
directory entry's display name followed by `@<username>`, or `@<username>` alone when it has none.
Admin only: it reads `GET /v1/users` (`users:admin`). A member sees `owner.label` where AC0
provides an owner, else `@username`; policies have no owner in VAM, so nothing is added for
members.
Proves: Unproven (unit test: src/components/marketplace/MarketplacePoliciesList.test.tsx::policy owner shows the display name and username)
Contract: GET /v1/users `users[].displayName`
Status: pending

**AC-R116** WHEN Org Settings shows a skill or policy owner (`SkillsTable.tsx:103-106`,
`PoliciesTable.tsx:104`) or the agent wizard's skill step shows one (`AgentSkillsStep.tsx:57-61`,
`:316`) THE SYSTEM SHALL use the same name rule (AC-R102) from `owner`, or, for an org admin
only, from the user directory (`GET /v1/users`, `users:admin`); a member sees `owner.label`
where AC0 provides it, else `@username`. A skill owner is never shown as a raw id; policy views
for members have no owner in VAM, so none is shown.
Proves: Unproven (unit tests: src/components/org/OrgSettingsSkillsWorkspace.test.tsx::owner column shows the display name;
src/components/agents/AgentSkillsStep.test.tsx::shows the owner's label)
Contract: SkillPackageRecord `owner`; GET /v1/users `displayName`
Status: pending

### Staying inside the frozen JSON

**AC-R117** WHEN AC3a ships THE SYSTEM SHALL call only vamd routes the app already calls plus
`PUT /v1/me/display-name` and `PUT /v1/users/{id}/display-name`, and `e2e/display-names.spec.ts`
SHALL be listed in `E2E_SPECS` (`.github/workflows/pr-tests.yml:26-29`).
Proves: every scenario in e2e/display-names.spec.ts (its mock answers 404 to any other vamd path
and the test fails if one is called)
Contract: VAM docs/api/openapi.yaml after AC0
Status: pending

## Scenarios to add (pending)

All in `e2e/display-names.spec.ts`, Desktop Web project, vamd mocked by `displayNamesMock.ts`.

- `the-header-and-profile-show-the-display-name`: given `/v1/me` with `username`
  `ada@example.com` and `displayName` "Ada Lovelace"; when the app opens and the person opens the
  profile menu and then the Profile page; then the pill and menu read "Ada Lovelace" with
  `ada@example.com` under it, and Profile shows the name and a "Display name" row; with no
  `displayName` both show the username and the row reads "Not set".
- `a-member-sets-and-clears-their-display-name`: given no display name; when the person saves
  "  Ada L  " on Profile; then the PUT body is `{displayName: "Ada L"}` with an `Idempotency-Key`,
  and the header reads "Ada L" without a reload; when they save an empty field; then a second PUT
  with a different key sends `""` and the header reads the username.
- `a-refused-display-name-is-explained`: given the mock answering 400
  `display_name_invalid: matches another user's username`, then 500; when the person saves each
  time; then the first shows the server's message, the second "Could not save your name. Try
  again.", and the header and `vam_saved_user` keep the old name.
- `an-org-admin-names-users`: given an org admin and users `bob` (display name "Bob Stone"),
  `cara` (none) and `operator`; when the admin opens Users; then `bob`'s row reads "Bob Stone"
  over `bob` and searching "stone" finds it; when they create `dan` with display name "Dan" and
  then name `cara` "Cara M" from the inspector; then `POST /v1/users` carries `displayName`, the
  PUT carries an `Idempotency-Key`, both rows show the names, and the `operator` inspector offers
  no "Edit name"; a create answering 409 `username_matches_display_name:` keeps the dialog open
  with the message under the username.
- `an-access-request-shows-the-requesters-name`: given an agent admin and a pending request with
  `userId`, `username` `bob` and `label` "Bob Stone"; when the admin opens Review; then the row
  reads "Requested by Bob Stone" with `bob` beside it and the Approve button is labelled with
  "Bob Stone"; a request without `label` reads "Requested by bob".
- `marketplace-owner-lines-show-names-not-ids`: given `GET /v1/agents` with one agent owned by
  `usr_bob` carrying `owner` {label "Bob Stone"}, one marketplace install with
  `ownerUserId: marketplace:squrell`, `origin.marketplace: squrell` and no `owner`, and one agent
  with neither; when a member opens each agent's detail, and a skill with `owner`; then they read
  "by Bob Stone", "from Squrell" and no owner line, the skill reads "by Bob Stone", no page shows
  `usr_bob` or `marketplace:squrell`, and the "Created by me" filter, for a member whose `userId`
  is `usr_bob`, lists the first agent.

Existing tests that must stay green: `e2e/my-assistant.spec.ts`, `e2e/agent-access.spec.ts`,
`src/pages/ProfilePage.test.tsx`, `src/components/dashboard/DashboardHeader.test.tsx`,
`src/components/org/OrgSettingsUsersWorkspace.test.tsx`,
`src/components/marketplace/AccessReviewQueue.test.tsx`, `src/services/userAdmin.test.ts`,
`src/types/vam.me.test.ts`.

## Decisions

Approved by the coordinator for Roshan under his fast-track, 2026-12-07. Q1, Q2, Q3, Q5 and Q6 are accepted as recommended; Q4 as below.

1. **Owner lines outside the Marketplace:** included (AC-R116), no new JSON.
2. **Admins renaming an existing user:** "Edit name" in the user inspector, hidden for the
   `operator` row, deactivated users may be named (AC-R110).
3. **Header menu second line:** the real username, no made-up address, also in the Delete
   account dialog (AC-R103). App-only UX; no owner decision needed.
4. **Marketplace install names:** app-only mapping `squrell` to "Squrell", other ids as served
   (AC-R112). A marketplace display name on `origin` is under "Explicitly later"; no VAM change.
5. **Policy owners:** only the directory's display name for admins (AC-R115); nothing for members.
6. **Client-side checks:** trim and a 64-character limit only; the server's rules stay
   server-side.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-07 | AC-R103, scenario text | A | orchestrator | direct commit | Delete-account dialog is in `DashboardHeader.tsx:491`; marketplace scenario expects "from Squrell" (matches Decision 4). |
