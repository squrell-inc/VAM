---
feature: share-links
code: SL
lane: feat/share-links
phase: 3
title: Share links
status: shipped
shipped_at: 2026-12-09
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-share-links.md on feat/share-links (sections 2, 3, 4, 5, 6, 8); https://claude.ai/artifact/Hi4UKA6rtxnoGgWkmX5iNa
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # audience fields and routes, read check, read log, node sharing setting
  - Squrell-App   # /p/:pageId, Share dialog, viewer banner, read-only bridge
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
new_routes:
  - GET /v1/pages/{id}/audience
  - PUT /v1/pages/{id}/audience
  - GET /v1/node/sharing
  - PUT /v1/node/sharing
changed_routes:
  - GET /v1/pages/{id}                 # audience check, viewerMode, shareUrl, audience
  - GET /v1/pages/{id}/assets/{*path}  # audience check
  - DELETE /v1/pages/{id}              # also deletes audience rows and read log
depends_on_specs:
  - artifacts-dashboard-1-store-viewer.md (2a, code PG): pages table, page routes, viewer component. SL changes PG-R27 for page and asset reads only.
  - page-protocol-2-page-protocol.md (1b, code PP): locked frame, bridge v1, `open` with the app's link-out confirm (PP-R19).
locked_decisions_relied_on:
  - Design question 1: three audiences, only me (`owner`), named people (`users`), whole org (`org`), set by the owner.
  - Design question 2: a reader outside the audience gets the same 404 body as a missing page.
  - Design question 3: one node setting `orgSharing`, on by default, set by an org admin through `GET/PUT /v1/node/sharing`.
  - Design question 4: viewers cannot re-share.
  - Design question 5: anyone-with-the-link is not in this phase.
  - Design question 6: who opened a page is a `readers` field on the audience route.
  - Design question 7: vamd adds `shareUrl` to the owner's page read.
  - Design question 8: an `org` viewer needs no access to the agent that made the page.
  - Cards are Blocks and are read through the same page GET as documents and decks (Blocks research, 8 Dec 09:05Z).
---

# 3: Share links

Notes: line numbers are VAM `193165b` and Squrell-App `d61e7f6`. 2a requirements are not repeated here.

## Intent

The owner of a document, deck or card can let named people or the whole org read it at
`<appUrl>/p/<pageId>`. vamd checks the reader on every page and asset read; anyone else gets 404.
Readers see the current version, read only, under a banner naming the owner and the agent.

## Out of scope

- Anyone-with-the-link, a "shared with me" list, pinning shared cards (Later).
- Viewer refresh, viewers using action buttons, groups, comments, edit rights, expiry (Later).
- A viewer page served by vamd for nodes with no web app; share to Slack or email (Later).

## Requirements

**SL-R1** WHEN vamd starts THE SYSTEM SHALL add `pages.audience` (default `owner`), `pages.audience_updated_at`, `page_audience_users` and `page_reads` as in design section 3.
Proves: Unproven: vam-orchestrator share tables
Status: met

**SL-R2** WHEN anyone other than the owner reads `GET /v1/pages/{id}` THE SYSTEM SHALL allow it only if `audience = users` and the caller is in `page_audience_users`, or `audience = org`, `orgSharing` is on and the caller is an active user.
Proves: a-page-shared-with-named-people-reads-for-them-only
Contract: GET /v1/pages/{id}, 200
Status: met

**SL-R3** WHEN a reader fails the check, or the page owner is deactivated, THE SYSTEM SHALL answer 404 with the same body as a missing page.
Proves: a-page-shared-with-named-people-reads-for-them-only
Contract: GET /v1/pages/{id}, 404
Status: met

**SL-R4** WHEN anyone other than the owner reads `GET /v1/pages/{id}/assets/{*path}` THE SYSTEM SHALL apply the same check, answering 404 on failure.
Proves: a-removed-reader-gets-not-found-on-the-next-read
Contract: GET /v1/pages/{id}/assets/{*path}, 200, 404
Status: met

**SL-R5** WHEN the check runs THE SYSTEM SHALL use the audience as stored at that moment, caching nothing, so a change applies on the next page or asset read.
Proves: a-removed-reader-gets-not-found-on-the-next-read
Status: met

**SL-R6** WHEN `orgSharing` is off THE SYSTEM SHALL treat a page with `audience = org` as `owner` on reads, keeping the stored value.
Proves: turning-org-sharing-off-hides-org-pages
Status: met

**SL-R7** WHEN a deactivated user, an App key, a seeded `operator` or `local` row or a `marketplace:` row reads a shared page THE SYSTEM SHALL answer 404.
Proves: an-org-page-reads-for-every-active-member
Contract: GET /v1/pages/{id}, 404
Status: met

**SL-R8** WHEN a page read succeeds THE SYSTEM SHALL return `viewerMode` as `owner` for the owner and `viewer` for anyone else.
Proves: a-page-shared-with-named-people-reads-for-them-only
Contract: GET /v1/pages/{id}, 200
Status: met

**SL-R9** WHEN the owner reads `GET /v1/pages/{id}` THE SYSTEM SHALL add `audience` and `shareUrl`, built as `<appUrl>/p/<pageId>` from the node's `appUrl` (`node_notify.rs:45`), or null when no `appUrl` is set.
Proves: the-owner-shares-a-page-from-the-share-dialog; Unproven: vam-orchestrator owner page read adds audience and shareUrl
Contract: GET /v1/pages/{id}, 200
Status: met

**SL-R10** WHEN a viewer reads a page THE SYSTEM SHALL leave out `spaceId`, `path`, `refresh`, `cleanReport`, `audience`, `shareUrl` and any run id.
Proves: a-page-shared-with-named-people-reads-for-them-only; Unproven: vam-orchestrator viewer page read leaves out owner fields
Contract: GET /v1/pages/{id}, 200
Status: met

**SL-R11** WHEN a viewer asks for a `?version=` other than the current one, on the page or an asset, THE SYSTEM SHALL answer 404.
Proves: Unproven: vam-orchestrator viewer old version 404
Contract: GET /v1/pages/{id}, 404
Status: met

**SL-R12** WHEN anyone other than the owner calls `GET /v1/pages/{id}/versions` or `DELETE /v1/pages/{id}` THE SYSTEM SHALL keep answering 404 as in 2a.
Proves: a-viewer-cannot-see-or-change-the-audience
Contract: GET /v1/pages/{id}/versions, 404
Status: met

**SL-R13** WHEN a non-owner's page read (not an asset read) is allowed THE SYSTEM SHALL upsert one `page_reads` row per reader per page per UTC day, setting `version`, `count`, `first_at` and `last_at`.
Proves: the-owner-sees-who-opened-a-shared-page
Status: met

**SL-R39** WHEN anyone other than the owner reads a page or asset THE SYSTEM SHALL count the read against the existing per-user API rate limit.
Proves: Unproven: vam-orchestrator shared page reads count toward the user rate limit
Status: met

**SL-R14** WHEN the read log write fails THE SYSTEM SHALL still answer the read and log the failure.
Proves: Unproven: vam-orchestrator read log failure does not fail read
Status: met

**SL-R15** WHEN the daily sweep runs THE SYSTEM SHALL delete `page_reads` rows older than 90 days.
Proves: Unproven: vam-orchestrator read log sweep
Status: met

**SL-R16** WHEN a page is deleted or its App Space is erased THE SYSTEM SHALL delete its `page_audience_users` and `page_reads` rows.
Proves: Unproven: vam-orchestrator page delete removes audience and reads
Contract: DELETE /v1/pages/{id}, 204
Status: met

**SL-R17** WHEN the owner sends `GET /v1/pages/{id}/audience` THE SYSTEM SHALL return `{audience, users:[Person], orgSharing, shareUrl, readers}`, readers from the last 90 days, newest first, at most 200.
Proves: the-owner-sees-who-opened-a-shared-page
Contract: GET /v1/pages/{id}/audience, 200
Status: met

**SL-R18** WHEN anyone other than the owner calls `GET` or `PUT /v1/pages/{id}/audience` THE SYSTEM SHALL answer 404.
Proves: a-viewer-cannot-see-or-change-the-audience
Contract: GET /v1/pages/{id}/audience, 404; PUT /v1/pages/{id}/audience, 404
Status: met

**SL-R19** WHEN the owner sends `PUT /v1/pages/{id}/audience` with a valid body THE SYSTEM SHALL store it, set `audience_updated_at`, and return the same body as GET, with no run receipt entry.
Proves: a-page-shared-with-named-people-reads-for-them-only
Contract: PUT /v1/pages/{id}/audience, 200
Status: met

**SL-R20** WHEN the PUT sets `audience` to `owner` or `org` THE SYSTEM SHALL delete the page's `page_audience_users` rows.
Proves: an-org-page-reads-for-every-active-member
Status: met

**SL-R21** WHEN the PUT has an unknown audience, or `users` without 1 to 50 `userIds`, or a `userId` that is unknown, deactivated, the owner's own, seeded `operator`/`local` or `marketplace:`, THE SYSTEM SHALL answer 400 `audience_invalid` and change nothing.
Proves: a-bad-audience-is-refused
Contract: PUT /v1/pages/{id}/audience, 400
Status: met

**SL-R38** WHEN the owner sends `PUT /v1/pages/{id}/audience` and a stored named user has since been deactivated THE SYSTEM SHALL drop that user's `page_audience_users` row.
Proves: Unproven: vam-orchestrator audience put drops deactivated users
Contract: PUT /v1/pages/{id}/audience, 200
Status: met

**SL-R22** WHEN the PUT sets `audience = org` while `orgSharing` is off THE SYSTEM SHALL answer 403 `org_sharing_off`.
Proves: turning-org-sharing-off-hides-org-pages
Contract: PUT /v1/pages/{id}/audience, 403
Status: met

**SL-R23** WHEN a `users:admin` caller sends `GET /v1/node/sharing` THE SYSTEM SHALL return `{orgSharing}`, true by default; without `users:admin` 403.
Proves: turning-org-sharing-off-hides-org-pages
Contract: GET /v1/node/sharing, 200, 403
Status: met

**SL-R24** WHEN a `users:admin` caller sends `PUT /v1/node/sharing` with `{orgSharing}` and an `Idempotency-Key` THE SYSTEM SHALL store it like the notify settings and return `{orgSharing}`.
Proves: turning-org-sharing-off-hides-org-pages
Contract: PUT /v1/node/sharing, 200
Status: met

**SL-R25** WHEN `PUT /v1/node/sharing` has a bad body THE SYSTEM SHALL answer 400, and without `users:admin` 403.
Proves: Unproven: vam-orchestrator node sharing put errors
Contract: PUT /v1/node/sharing, 400, 403
Status: met

**SL-R26** WHEN an App key calls any new route THE SYSTEM SHALL answer 403 from the existing allowlist (`api/auth.rs:290`); scope is `runs:write`.
Proves: Unproven: vam-orchestrator app key refused on share routes
Contract: GET /v1/pages/{id}/audience, 403
Status: met

**SL-R27** WHEN the app routes are built THE SYSTEM SHALL add `/p/:pageId` to `src/routes/AppRoutes.tsx` inside the signed-in layout, so an unsigned reader logs in and comes back (`AppRoutes.tsx:134-147`).
Proves: an-unsigned-reader-signs-in-and-lands-on-the-page
Status: met

**SL-R28** WHEN `/p/:pageId` gets `viewerMode: owner` THE SYSTEM SHALL show the same view as `/pages/:pageId`.
Proves: the-owner-shares-a-page-from-the-share-dialog
Status: met

**SL-R29** WHEN `/p/:pageId` gets `viewerMode: viewer` THE SYSTEM SHALL show lane 2's viewer under a host banner "Shared by <owner> · made by agent <name> · read only", with no Share, Pin or Refresh control.
Proves: a-shared-link-opens-read-only-with-a-banner
Status: met

**SL-R30** WHEN a viewer frame sends any bridge message other than height, print, theme or `open` THE SYSTEM SHALL drop it and log it.
Proves: Unproven: Squrell-App viewer frame drops action messages
Status: met

**SL-R40** WHEN a viewer frame sends bridge `open` THE SYSTEM SHALL still pass it through the app's link-out confirm, as for the owner (PP-R19).
Proves: Unproven: Squrell-App viewer frame open shows the link-out confirm
Status: met

**SL-R31** WHEN `/p/:pageId` gets 404 THE SYSTEM SHALL show "This page does not exist or you do not have access".
Proves: a-link-the-reader-may-not-see-shows-not-found
Status: met

**SL-R32** WHEN the owner views a page in owner mode THE SYSTEM SHALL offer a Share control that opens the Share dialog.
Proves: the-owner-shares-a-page-from-the-share-dialog
Status: met

**SL-R33** WHEN the Share dialog opens THE SYSTEM SHALL show the audience choice, a people picker on `GET /v1/people?q=` (2 or more characters), Copy link and the "Who opened it" list, and save with `PUT /v1/pages/{id}/audience`.
Proves: the-owner-shares-a-page-from-the-share-dialog
Status: met

**SL-R34** WHEN `orgSharing` is false THE SYSTEM SHALL grey out the whole-org choice in the Share dialog with the reason.
Proves: Unproven: Squrell-App share dialog org off
Status: met

**SL-R35** WHEN `shareUrl` is null on web THE SYSTEM SHALL copy `<own origin>/p/<pageId>`.
Proves: Unproven: Squrell-App share dialog no app url web
Status: met

**SL-R36** WHEN `shareUrl` is null on desktop THE SYSTEM SHALL show "Ask your admin to set the app address" in place of Copy link.
Proves: Unproven: Squrell-App share dialog no app url desktop
Status: met

**SL-R37** WHEN anyone sends `GET /v1/pages` THE SYSTEM SHALL list only the caller's own pages, never pages shared with them.
Proves: a-viewer-cannot-see-or-change-the-audience
Contract: GET /v1/pages, 200
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `a-page-shared-with-named-people-reads-for-them-only`
- `an-org-page-reads-for-every-active-member`
- `turning-org-sharing-off-hides-org-pages`
- `a-removed-reader-gets-not-found-on-the-next-read`
- `a-viewer-cannot-see-or-change-the-audience`
- `the-owner-sees-who-opened-a-shared-page`
- `a-bad-audience-is-refused`

Squrell-App `e2e/share-links.spec.ts`, Desktop Web, vamd mocked:
- `a-shared-link-opens-read-only-with-a-banner`
- `a-link-the-reader-may-not-see-shows-not-found`
- `the-owner-shares-a-page-from-the-share-dialog`
- `an-unsigned-reader-signs-in-and-lands-on-the-page`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | SL-R7 | A | coordinator 2026-12-08 21:05Z | W1 | A deactivated user and an App key never reach the handler: a deactivated user's keys are revoked and refused at authentication (403 `API key has been revoked`, not 401; `keys.rs`), an App key is refused by the allowlist (403, `api/auth.rs`). `page_share::page_access` also refuses both, with the seeded `operator`/`local` and `marketplace:` rows; unit tests prove it. The org scenario proves the 404 with the seeded `operator` reading a member's org page. |
| 2026-12-08 | SL-R10 | A | coordinator 2026-12-08 21:05Z | W1 | `GET /v1/pages/{id}` returns no `refresh` or `cleanReport` today, so there is nothing to drop. The viewer response leaves out `page.spaceId`, `page.path`, `audience`, `shareUrl` and every run id, and `version.clean.warnings` (the cleaner warnings) becomes `[]`. |
| 2026-12-08 | SL-R39 | A | coordinator 2026-12-08 21:05Z | W1 | The existing limiter is per key, not per user: `key_layer` already charges every authenticated read to its key's bucket. No new code; a test proves a viewer's page reads are refused with 429 once the reader's bucket is spent. |
| 2026-12-08 | SL-R30 | A | coordinator 2026-12-08 21:05Z | W1 | Wording, App side (W3): a viewer frame keeps `ready`, `size`, `scroll` and `open`; it drops `action` with a log and no reply (today `readOnly` replies "Actions are not available here"). `print` and `theme` are host-to-frame messages. |
| 2026-12-24 | SL-R32, SL-R33 | B | Roshan 2026-12-24 09:45Z | | For an app the Share window says apps cannot be shared yet (AR-R1, AR-R2 of app repairs (`app-repairs/1-app-repairs.md`)). |
| 2026-12-30 | SL-R19 | B | Roshan 2026-12-30 04:20Z | | Sharing a small app moves it first, and an old app is refused (TA-R1, TA-R3). From `team-apps/1-own-place.md`. |
| 2026-12-30 | SL-R2, SL-R3, SL-R6, SL-R10, SL-R17, SL-R19, SL-R20, SL-R21, SL-R37 | B | Roshan 2026-12-30 18:53Z | | For apps: levels, people beside `org` who keep their level when the switch is off, a closed owner's account, what a colleague sees and `?shared=true` (TA-R40 to TA-R44, TA-R50, TA-R52, TA-R53). From `team-apps/2-levels.md`. |
| 2026-12-30 | SL-R29, SL-R30 | B | coordinator for Roshan 2026-12-30 19:18Z | | For a shared app the line above it is "Shared by <owner>. You can look." with "look" and "Shared by <owner>." with "use" or "change", and it can be pinned. With "use" or "change" its buttons press; with "look" forms and pressing buttons are off, but its screens and tabs work (TA-R84). Other pages stay as they are. From team-apps/3-in-squrell-app.md in Squrell-App. |
| 2026-12-30 | SL-R32, SL-R33 | B | coordinator for Roshan 2026-12-30 19:18Z | | The owner of a small app gets the same window with a level for each named person (Look, Use, Change) and for the whole org (Look, Use), and named people also beside "Whole org" (TA-R75 to TA-R77). Ends the row of 2026-12-24 for small apps; an app in the old format still can't be shared. From team-apps/3-in-squrell-app.md in Squrell-App. |
| 2026-12-30 | SL-R13 | B | Roshan 2026-12-30 18:53Z | | For an app, `?since=` isn't counted as a read (TA-R55). From `team-apps/2-levels.md`. |
