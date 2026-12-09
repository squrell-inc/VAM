# Lane 3 design: Share links

Branch `feat/share-links` (VAM and Squrell-App) · 8 Dec 2026 · main VAM 193165b, Squrell-App d61e7f6

## 1. What it solves

Today a person can hand a colleague an agent's work only as a file. This lane adds a link `<app address>/p/<pageId>` to a document, deck or card. vamd checks the reader on every read. Readers see a read-only snapshot with a banner naming the owner and the agent.
Scope: https://claude.ai/artifact/6nFh16vD9pFcnVDEy6KapW

## 2. How it works

```mermaid
flowchart TB
  O["Owner opens Share on a page"] --> D["Share dialog drawn by the app"]
  D --> AU["Pick: only me, named people, whole org"]
  AU --> PUT["PUT /v1/pages/id/audience"]
  PUT --> DB[("pages.audience and page_audience_users")]
  D --> CP["Copy link: shareUrl from the page read"]
  U["Someone opens /p/id"] --> SI{"Signed in?"}
  SI -->|no| LG["Login, then back to /p/id"]
  SI -->|yes| RD["GET /v1/pages/id"]
  LG --> RD
  RD --> CK{"vamd audience check now"}
  CK -->|"owner"| OW["Owner mode: full page view"]
  CK -->|"allowed"| VW["Viewer mode: snapshot, banner, read-only bridge"]
  CK -->|"not allowed"| NF["404, same body as a missing page"]
  VW --> LOG[("page_reads: one row per reader per day")]
```

The owner picks an audience. The default is `owner` (only me). The link holds no secret: it is the page id on the app's address. Every read of the page and of each asset goes through vamd, and vamd checks the reader against the audience at that moment. So a change takes effect on the next read. A reader who may not see the page gets exactly the 404 a missing page gets. This follows the existing rule "a foreign id answers 404 exactly as a missing one does" (openapi `/v1/spaces/{id}`).

A viewer always sees the current version, the same snapshot the owner sees. Nothing a viewer does wakes the owner's machine. Lane 2's reads never need a VM anyway. In the frame, the app's bridge drops every action message from a viewer frame. Only open link (with the app's confirm), height and print work.

```mermaid
sequenceDiagram
  participant B as Reader browser
  participant A as Squrell-App
  participant V as vamd
  B->>A: open /p/pg_x
  A->>A: not signed in, save redirect, login
  A->>V: GET /v1/pages/pg_x with Bearer
  V->>V: owner? audience? node orgSharing on?
  alt not allowed
    V-->>A: 404 page not found
    A-->>B: Not found screen
  else allowed
    V->>V: upsert page_reads row
    V-->>A: page, version, viewerMode viewer
    A->>V: GET assets, same check
    A-->>B: banner and locked frame, read-only
  end
```

```mermaid
stateDiagram-v2
  [*] --> owner
  owner --> users: owner names people
  owner --> org: owner picks whole org
  users --> org: owner picks whole org
  org --> users: owner names people
  users --> owner: owner picks only me
  org --> owner: owner picks only me
  org --> orgOff: admin turns org sharing off
  orgOff --> org: admin turns it on again
```

`orgOff` is not stored. The page keeps `audience = org`, and while the node setting is off, reads treat it as `owner`. Turning the setting back on restores access.

Link address. vamd builds `shareUrl` from the node's `appUrl` (`node_notify.rs:45`) as `<appUrl>/p/<pageId>`. If no `appUrl` is set, `shareUrl` is null. The web app then falls back to its own origin. The desktop app shows "Ask your admin to set the app address". On hosted, nginx passes `/v1/` to vamd on the same origin (`nginx.conf:20-21`), and `location /` already serves the app for `/p/...` (`nginx.conf:16-17`), so nginx needs no change.

## 3. Data

| Table or field | Type | Written by |
|---|---|---|
| `pages.audience` (lane 2 table) | TEXT NOT NULL DEFAULT `owner` CHECK in (`owner`,`users`,`org`) | audience route, owner only |
| `pages.audience_updated_at` | INTEGER NULL | audience route |
| `page_audience_users` | `page_id` TEXT, `user_id` TEXT, `added_at` INTEGER, PK `(page_id, user_id)` | audience route; rows kept only while `audience = users` |
| `page_reads` | `page_id` TEXT, `reader_user_id` TEXT, `day` TEXT (UTC `YYYY-MM-DD`), `version` INTEGER (last read), `count` INTEGER, `first_at` INTEGER, `last_at` INTEGER, PK `(page_id, reader_user_id, day)` | vamd on each allowed read by a non-owner (page read only, not assets) |
| Node setting `orgSharing` | bool, default true, stored like the notify settings | node sharing route, org admin |

`DELETE /v1/pages/{id}` (lane 2) also deletes its audience rows and read log.

## 4. Interfaces

All routes need `runs:write`. App keys are refused by the existing allowlist (`api/auth.rs:290`).

### Lane 2 routes, extended

`GET /v1/pages/{id}` and `GET /v1/pages/{id}/assets/{*path}`:
- Allowed when the caller is the owner; or `audience = users` and the caller is in `page_audience_users`; or `audience = org`, `orgSharing` is on and the caller is an active user. The owner must also be active. Otherwise 404 `page not found`.
- New response fields: `viewerMode` (`owner` or `viewer`); `shareUrl` (string or null; owner only); `audience` (owner only).
- In viewer mode the response leaves out `spaceId`, `path`, `refresh` and `cleanReport`. `?version=` other than the current one is 404. `GET /v1/pages/{id}/versions` stays owner only (404 for viewers).
- `GET /v1/pages` lists only the caller's own pages (unchanged).

### New routes

| Route | Request | Response | Errors |
|---|---|---|---|
| `GET /v1/pages/{id}/audience` | | `{audience, users:[Person], orgSharing, shareUrl, readers:[{userId, displayName, firstAt, lastAt, count, version}]}`; readers from the last 90 days, newest first, at most 200 | 404 (not the owner) |
| `PUT /v1/pages/{id}/audience` | `{audience, userIds?}`; `userIds` required for `users`, 1 to 50 | the same body as GET | 400 `audience_invalid` (unknown, deactivated, own, seeded `operator`/`local` or `marketplace:` id, or over 50); 403 `org_sharing_off`; 404 |
| `GET /v1/node/sharing` | | `{orgSharing}` | 403 without `users:admin` |
| `PUT /v1/node/sharing` | `{orgSharing}`, `Idempotency-Key` | `{orgSharing}` | 400, 403 |

`Person` is the existing schema used by `GET /v1/people`. The Share dialog uses `GET /v1/people?q=` as it is today: it needs 2 or more characters and returns at most 5 people (openapi `/v1/people`).

### Bridge v1 (lane 1 defines)
Viewer frames use only height, print, theme and open link. The app drops any action message from a viewer frame and logs it. No new message is needed.

### Squrell-App
- `/p/:pageId` is added to `src/routes/AppRoutes.tsx` inside the signed-in layout. An unsigned reader is sent to `/login`, and the target is saved, as the layout already does (`AppRoutes.tsx:134-147`).
- It reuses lane 2's viewer component. In owner mode it is the same as `/pages/:pageId`. In viewer mode it shows a host banner above the frame: "Shared by <owner> · made by agent <name> · read only", with no Share, Pin or Refresh controls.
- Not found: a plain screen, "This page does not exist or you do not have access". The same text covers both cases.
- Share dialog (owner only): audience radio, people picker, Copy link, "Who opened it" list. The whole-org option is greyed out with a reason when `orgSharing` is false.

## 5. Permissions and safety

- Only the owner can read or set the audience, so viewers cannot re-share. Viewers get 404 on the audience route, and their app shows no Share control.
- Everything except the owner's own read is checked on every request. Nothing is cached in a link. Removing a person cuts access on their next page or asset read. A frame that is already open keeps what it loaded until it is reloaded.
- The page is shown only in lane 1's locked frame: no network, no script by the model, read-only bridge. This blocks the stored-attack and tracking-pixel risks the research names (frame-security §5).
- A viewer gets no access to the owner's agents, Space, threads, runs or other pages. Viewer responses carry no Space, path or run ids.
- Org sharing means every active user on this node. Deactivated users, App keys, seeded and `marketplace:` rows are never readers.
- The read log stores who and when, never content. One row per reader per page per day bounds its size. Rows older than 90 days are deleted by a daily sweep.
- Audience changes are not run actions, so nothing goes on a run receipt. `pages.audience_updated_at` records the last change.
- Reads by others count against the existing per-user API rate limit.

## 6. Failure paths

| Case | What happens |
|---|---|
| Reader not signed in | Login, then back to `/p/<id>` |
| Reader removed while the page is open | The next reload or asset fetch is 404 |
| Page deleted, or its App Space erased | 404 for everyone; audience rows and read log are deleted with it |
| Owner deactivated | Viewers get 404; the page stays for an admin's later handling |
| Named user deactivated | Their row stays but never matches; dropped on the next PUT |
| Org sharing turned off | `org` pages read as `owner` at once; PUT with `org` is 403 |
| `appUrl` not set | `shareUrl` is null; web falls back to its origin; desktop shows a hint |
| Node with no web app | The link has nowhere to open (out of scope, tracked) |
| Read log write fails | The read still succeeds; the failure is logged |

## 7. What it changes in existing designs

| Item | Relation | Note |
|---|---|---|
| Lane 2 `GET /v1/pages/{id}` and assets | extends | audience check, `viewerMode`, `shareUrl` |
| Lane 2 `pages` table | extends | `audience`, `audience_updated_at` |
| `api/auth.rs` bearer check | used as is | no cookies and no new sign-in method |
| `GET /v1/people` | used as is | people picker |
| Node `appUrl` (notify settings) | used as is | read by vamd to build `shareUrl` |
| nginx `/v1/` proxy and SPA fallback | used as is | no change |
| Node settings pattern (`/v1/node/notify`) | builds on | new `/v1/node/sharing` |
| Lane 1 bridge v1 | builds on | viewer frames drop actions |

## 8. Phases

1. **Share links**: audience field and routes, the check on page and asset reads, read log, org sharing setting, `/p/:pageId`, Share dialog and banner. Size S to M. Depends on lane 2 phase 1. One phase: there is no spike, and it is under L.

## 9. Questions

1. Add the audience route and the three audiences (only me, named users, whole org)? **Your choice (open).** Recommended: yes.
2. Answer "not found" to people outside the audience? Recommended: yes, the same 404 body as a missing page.
3. May an org admin turn off whole-org sharing? Recommended: yes, one node setting, on by default. It needs new routes `GET/PUT /v1/node/sharing`. **Your choice (open), found in design.** Recommended: add them, using the `/v1/node/notify` pattern.
4. Can a viewer re-share? Recommended: no, owner only.
5. Decide anyone-with-the-link now? **Your choice (open).** Recommended: no, later as its own choice.
6. Where does the owner see who opened a page? **Your choice (open), found in design.** Recommended: a `readers` field on `GET /v1/pages/{id}/audience`, so no extra route.
7. Link address from `appUrl`, which today lives in the notify settings and is readable only by admins? **Your choice (open), found in design.** Recommended: vamd adds `shareUrl` to the owner's page read, so members never need the admin route.
8. Should viewers of an `org` page also need access to the agent that made it? Recommended: no. The page is content, not the agent.

## 10. Please confirm

Please confirm the one phase and your answers to questions 1, 3, 5, 6 and 7.

---

## Appendix: Code re-checked on main (VAM 193165b, Squrell-App d61e7f6)

| Cited | On main today | Note |
|---|---|---|
| `api/auth.rs:342-360` bearer middleware | `bearer_auth_middleware` at 342; `extract_bearer` at 864 | bearer header only, no cookies |
| `api/auth.rs:290` `app_key_allows` allowlist | present | new routes are not on it, so App keys get 403 |
| `GET /v1/people` (`api/mod.rs:143`, `api/people.rs:171`) | present | `runs:write`, 2 to 64 chars, 5 results, 60 a minute |
| `orchestrator/src/node_notify.rs:45` `app_url` | same line, `appUrl` in `PUT /v1/node/notify` | https, no credentials |
| Squrell-App `nginx.conf:20-21` `/v1/` proxy | same lines | proxies to the hosted vamd; `location /` SPA fallback at 16-17 |
| Squrell-App `AppRoutes.tsx:134-147` saves redirect, then login | present | deep links survive sign-in |
| openapi `/v1/spaces/{id}`: foreign id is 404 as missing | present | the same rule is used for pages |
| `keys.rs:89` member scopes include `runs:write` | present | |

## Later, tracked

- Anyone-with-the-link (vamd's first open data route).
- A "shared with me" list and pinning shared cards.
- Viewer refresh with the viewer's own connection; viewers using action buttons.
- Groups as an audience; comments; edit rights.
- A viewer page served by vamd for nodes with no web app.
- Share to Slack or email; audience change history.
- Expiry dates on audiences.
