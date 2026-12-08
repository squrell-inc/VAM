# Lane 2 design: Artifacts and dashboard

Branch `feat/artifacts-dashboard` (VAM and Squrell-App) · 8 Dec 2026 · main VAM 193165b, Squrell-App d61e7f6

## 1. What it solves

Today an agent's card is only a run event with no address. Nobody can open it again, pin it, print it or share it, and there is no document, deck or dashboard. This lane stores Pages as pinned versions, shows them in chat and in a viewer with print, and adds a dashboard of pinned cards that people can refresh.
Scope: https://claude.ai/artifact/PbQ5RYeWmLjGpPbu3YfmuK

**Decided by Roshan 8 Dec (07:36Z):** pinned cards are written in **Blocks** and compiled by lane 1's compiler at publish; documents and decks stay HTML. Everything after publish (store, viewer, pins, refresh) is unchanged, except that for a Blocks page the page-version GET returns HTML that vamd renders at that moment with the latest snapshot (Blocks research, approved 8 Dec 09:05Z). A card needs a `page.json` only when it has actions.

## 2. How it works

```mermaid
flowchart TB
  A["Agent writes page.html and assets in its workspace"] --> T["Turn commit saves the files"]
  T --> P["Agent calls page_publish with path, kind, title"]
  P --> R{"Files in newest turn commit?"}
  R -->|no| E1["page_not_saved error to agent"]
  R -->|yes| C{"Lane 1 compiler or cleaner"}
  C -->|refused| E2["Typed cleaner error to agent"]
  C -->|clean| M["Page manifest written to CAS: cleaned HTML and assets"]
  M --> DB[("pages and page_versions rows")]
  DB --> EV["outbox.card with source page and pageId"]
  EV --> CH["Card or open-link tile in chat"]
  DB --> V["Viewer: document or deck, Print to PDF"]
  CH -->|Pin| PN[("pins")]
  SC["Skill tool card in chat"] -->|Pin| PN
  PN --> D["Dashboard grid, polls every 30 s"]
  D --> IN["Inbox tile from GET /v1/approvals"]
  D -->|"Refresh: click or open"| RR["Card refresh run, capped per card per hour"]
  RR -->|publishes same path| DB
  RR -->|fails| ST["Tile keeps last version, shows why"]
```

Publish. The agent writes files, then calls `page_publish` in a later step. A turn commit runs after any round that may write files (`turn_commit.rs:1-20`), so the files exist in the newest complete turn commit. vamd reads only the page file and the assets it names from that commit: from the directory on the process backend, or from the private image copy through `walk_ext4_image` with an `only` list on microVMs. Lane 1's cleaner is called as a module. vamd writes the cleaned HTML (as `index.html`) and the assets as chunks in the shared CAS, plus one small manifest in the Space's manifest folder. Every manifest there is a GC root (`gc.rs:13-35`), so this is the version's pin. vamd keeps no page bytes in SQLite.

Why copy at publish (the scope's open question). The workspace can change under a viewer at any moment: the next turn rewrites files, a stop rolls HEAD back (`session_end.rs:11-15`), and turn copies are pruned (`workspace.rs:1090`). So a pin to the live workspace is not stable. Copying only the page's own files into the CAS costs almost nothing, because the chunks dedupe with the workspace.

Identity. A page is keyed by `(spaceId, path)`. Publishing the same path again adds a version, so a refresh run needs no id. We keep the newest 20 versions. When an older version row is dropped, vamd deletes its manifest file, and GC sweeps the chunks.

Open. Every page read is served from the CAS with no VM. The app fetches the HTML and assets with the user's token, turns assets into `data:` URLs and mounts lane 1's locked frame. Documents and decks get the runtime. Display-only tiles get no runtime at all. Print calls the frame's print with the page's own `@media print` styles.

```mermaid
sequenceDiagram
  participant G as Guest agent
  participant V as vamd
  participant S as CAS store
  participant A as Squrell-App
  G->>V: page_publish {path, kind, title}
  V->>S: read page and named assets from newest turn commit
  V->>V: lane 1 clean, type and size checks
  V->>S: write chunks and page manifest
  V->>V: insert page_versions, prune past 20
  V-->>A: outbox.card {source: page, pageId, version}
  V-->>G: {pageId, version}
  A->>V: GET /v1/pages/{id}
  A->>V: GET /v1/pages/{id}/assets/{path}
  A->>A: data: URLs, mount locked frame
```

Refresh. A person presses Refresh on a pinned tile, or opens the dashboard while a tile is older than 30 minutes. vamd starts a short run as the page owner, with `runs.source = 'card_refresh:<pinId>'`, on the page's own refresh thread in its Space. The prompt is host text: the page's title and path, the maker's `refresh` note, and "update the data, then call page_publish with the same path". For a skill tool card, the prompt names the tool and the stored arguments. The tile shows the new version on the next 30 s poll.

```mermaid
sequenceDiagram
  participant A as Dashboard
  participant V as vamd
  participant G as Space VM
  A->>V: POST /v1/pins/{id}/refresh
  V->>V: owner, cap and busy checks
  V->>G: start run, source card_refresh
  G->>V: page_publish same path
  V->>V: new version, pin state done
  A->>V: GET /v1/pins with If-None-Match
  V-->>A: 200 with new updatedAt
```

```mermaid
stateDiagram-v2
  [*] --> idle
  idle --> running: refresh accepted
  running --> idle: run published a new version
  running --> failed: run error, stop, or no publish
  failed --> running: refresh accepted
  idle --> idle: 429 cap or 409 busy, nothing starts
```

Timed refresh uses the existing schedule tools as they are (15-minute floor, `vam-schedule/src/broker.rs:45`). The person asks the agent ("refresh this card every morning"). The agent creates a schedule whose run republishes the page. Those runs keep their `broker:` source and are not counted in the card cap.

## 3. Data

All tables are in vamd's SQLite. vamd writes every row; the agent never names an owner or a Space.

`pages`
| Field | Type | Written by |
|---|---|---|
| `page_id` | TEXT PK, `pg_` + 26 base32 (`spaces::mint_id`) | page_publish, first publish |
| `owner_user_id` | TEXT | page_publish, from the run's owner |
| `space_id`, `path` | TEXT, UNIQUE together | page_publish |
| `kind` | TEXT CHECK in (`card`,`document`,`deck`,`app`) | page_publish |
| `title` | TEXT, 1 to 120 chars | page_publish |
| `size` | TEXT NULL CHECK in (`s`,`m`,`l`), cards only | page_publish |
| `refresh_note` | TEXT NULL, up to 1000 chars | page_publish |
| `agent_urn`, `agent_version` | TEXT, from the run | page_publish |
| `origin_thread_id`, `refresh_thread_id` | TEXT, TEXT NULL | publish; first refresh |
| `current_version` | INTEGER | page_publish |
| `created_at`, `updated_at` | INTEGER unix s | page_publish |

`page_versions`: PK `(page_id, version)`.
| Field | Type | Note |
|---|---|---|
| `version` | INTEGER, 1, 2, 3 and so on | never reused |
| `manifest_hash` | TEXT | the page manifest in the Space's CAS |
| `source_manifest` | TEXT NULL | turn commit it was read from (provenance) |
| `run_id`, `call_id` | TEXT | the run and call that published it |
| `bytes_total`, `asset_count` | INTEGER | |
| `clean_report` | TEXT JSON | what lane 1's cleaner removed |
| `created_at` | INTEGER | |

`pins`
| Field | Type | Note |
|---|---|---|
| `pin_id` | TEXT PK, `pn_` + 26 | |
| `user_id` | TEXT | the person who pinned |
| `kind` | TEXT CHECK in (`page`,`tool_card`,`inbox`) | |
| `page_id` | TEXT NULL; UNIQUE `(user_id, page_id)` | kind page |
| `run_id`, `call_id`, `tool`, `skill` | TEXT NULL | kind tool_card, the newest call |
| `args_json` | TEXT NULL, up to 16 KiB | tool call arguments, from vamd's thread log |
| `space_id` | TEXT NULL | tool_card: where refresh runs |
| `size` | TEXT CHECK in (`s`,`m`,`l`) | |
| `position` | INTEGER | order on the board |
| `refresh_state` | TEXT CHECK in (`idle`,`running`,`failed`) | |
| `refresh_run_id`, `refresh_error` | TEXT NULL | |
| `pinned_at`, `refreshed_at` | INTEGER, INTEGER NULL | |

Kind `inbox` is at most one per user. Pinning a tool card stores no IR and no data: the list route reads them from the stored `outbox.card` event (`workflow_outbox`, `workflow.rs:3134`). The arguments come from the host-written thread log `ToolUse.arguments` (`thread_log.rs:235`) for that `callId`.

Changed: `runs.source` takes a new value, `card_refresh:<pinId>` (`catalog.rs:912`). The `outbox.card` payload takes a new `source: "page"` form.

## 4. Interfaces

### Built-in tool `page_publish` (host tool, `command: "host"`, side effect MUTABLE_LOCAL, no ask)

| Input | Type | Rule |
|---|---|---|
| `path` | string | workspace-relative entry file: `page.blocks` for kind `card` (Blocks, decided 8 Dec), an HTML file for `document` and `deck`; lane 1 rules |
| `kind` | `card`, `document`, `deck` | `app` is refused until lane 4 |
| `title` | string | 1 to 120 chars |
| `size` | `s`, `m`, `l` | cards only, default `s` |
| `refresh` | string | optional, up to 1000 chars: how to refresh |
| `show` | bool | default true: post the card in chat |

Output: `{"pageId","version","kind","title"}`. Errors (tool result text):
`page_not_saved` (the file is not in the newest turn commit; publish in a later step), `page_not_found_in_workspace`, `page_refused: <lane 1 reason>`, `asset_missing: <path>`, `asset_type: <path>`, `too_large`, `kind_not_supported`, `rate_limited` (at most 10 publishes a minute per run).
Side effect: rows and a manifest in vamd, and an `outbox.card` event. The receipt lists the call with `pageId`, `version` and `manifestHash`.

Card event (extends `outbox.card`, `orchestrator/src/outbox.rs`):
`{"source":"page","pageId","version","kind","title","size","card_id":"page:<pageId>"}`. `card_id` makes a republish in the same run update the card in place (`app/utils/outbox.ts`). The `show` tool and `SHOW_JIGS` stay unchanged (`vam-spec/src/outbox.rs:62`).

### Routes (scope `runs:write`; App keys are 403 by the existing allowlist; a page you don't own is 404, the same as a missing page)

| Route | Request | Response | Errors |
|---|---|---|---|
| `GET /v1/pages` | `?spaceId&kind&pageSize&pageToken` | `{pages:[PageSummary], pagination}` newest first | 400 |
| `GET /v1/pages/{id}` | `?version=n` (default current) | `{page: Page, version: {version, createdAt, html, assets:[{path, contentType, bytes, sha256}]}}` | 404 |
| `GET /v1/pages/{id}/versions` | | `{versions:[{version, createdAt, runId, bytesTotal}]}` | 404 |
| `GET /v1/pages/{id}/assets/{*path}` | `?version=n` | bytes, allow-listed `Content-Type`, `Cache-Control: private, immutable` | 404, 415 |
| `DELETE /v1/pages/{id}` | | 204; drops versions, manifests and every pin | 404 |
| `GET /v1/pins` | `If-None-Match` | `{pins:[Pin]}` with `ETag`; 304 when unchanged | |
| `POST /v1/pins` | `{kind, pageId}` or `{kind:"tool_card", runId, callId}` or `{kind:"inbox"}`, optional `size` | 201 `Pin` | 400, 404, 409 `already_pinned` |
| `PATCH /v1/pins/{id}` | `{size}` | `Pin` | 400, 404 |
| `PUT /v1/pins/order` | `{pinIds:[...]}` every pin once | 204 | 400 `order_mismatch` |
| `DELETE /v1/pins/{id}` | | 204; the page is untouched | 404 |
| `POST /v1/pins/{id}/refresh` | `Idempotency-Key` | 202 `{runId}` | 404, 409 `space_busy`, 409 `refresh_running`, 422 `not_refreshable`, 429 `refresh_cap` with `Retry-After` |

`Page` = `{pageId, kind, title, size, spaceId, path, agent:{urn, name}, owner:{userId, displayName}, currentVersion, createdAt, updatedAt}`.
`Pin` = `{pinId, kind, size, position, pinnedAt, refresh:{state, runId, error, refreshedAt}, page?: Page, toolCard?: {tool, skill, jig, ir, data, runId, callId, createdAt}, updatedAt}`.

### Bridge v1 messages this lane needs (lane 1 defines them)
ready, height (auto height in the viewer), print (app to frame), theme (app to frame), go to slide (deck viewer), open link (confirm drawn by the app).

### Squrell-App
`/dashboard` and `/pages/:pageId` are added to `src/routes/AppRoutes.tsx`. A `PageCard` in chat shows a card-kind page in a fixed-size frame with a Pin button. Documents and decks show an "Open" tile. `SkillCard` gets a Pin button in the chat view. The dashboard is a grid: S 1×1, M 2×1, L 2×2, with drag to reorder. Tiles that are off screen are not mounted. A host strip above each tile shows the agent, "made by an agent", "updated 5 min ago", Refresh, and a menu (open in chat, unpin). The Inbox tile lists pending approvals from `GET /v1/approvals`, and clicking one opens its thread.

## 5. Permissions and safety

- Only the owner can read, list, delete, pin or refresh a page in this lane (lane 3 adds viewers). The owner is the person whose run published the first version. On App Spaces that is the App owner.
- The agent can publish only into its own run's Space. Owner, Space and agent come from the leased run, never from the arguments.
- A page shows a person only content that lane 1 cleaned: no script, no outside addresses. Assets are checked by magic bytes against lane 1's allow-list and caps. vamd adds its own checks: 40 assets and 20 MiB per version, and 200 pages per Space.
- Refresh: owner only, 4 per card per hour (`VAMD_CARD_REFRESH_PER_HOUR`), one running at a time per pin, max run time 5 minutes. A refresh run is a non-person run: tools that refuse runs with a source (for example `notifications_list`) refuse it too. Approvals it raises park as usual and show in the Inbox tile.
- At each refresh start, the run checks that the owner may still use the agent (the existing start check).
- Pin records follow the user across web and desktop. Unpinning never deletes a page.

## 6. Failure paths

| Case | What happens |
|---|---|
| Publish in the same step as the write | `page_not_saved`; the agent publishes on its next step |
| Cleaner refuses, asset missing or over caps | Typed error; nothing is stored |
| vamd crashes mid-publish | The manifest is written before the row. An orphan manifest (no row) is deleted at start |
| Turn copy unreadable | `page_not_saved` with the reason; the agent can retry after its next write |
| Refresh run fails, is stopped, or ends without publishing | `refresh_state = failed`, `refresh_error` gets a short host reason, and the tile keeps its last version with the age shown |
| Space busy (another run is live) | 409 `space_busy`; the tile says "busy, try again" |
| Owner lost access to the agent | The run start is refused; the tile shows "agent no longer available"; reading still works |
| Connection expired during refresh | The run parks on reconnect as today; the Inbox tile and chat show it |
| App Space erased by retention (`app_retention.rs:362`) | The erase also deletes the Space's pages, versions and pins |
| Tool card's run erased | The tile shows "no longer available" with Unpin |
| Version pruned while open | The app keeps what it loaded; the next load shows the current version |

## 7. What it changes in existing designs

| Item | Relation | Note |
|---|---|---|
| `outbox.card` event | extends | new `source: "page"` with `pageId`; `show` unchanged |
| Workspace CAS and manifests | builds on | a page version is one more manifest in the Space's folder, so it is a GC root |
| "Version = pin to committed workspace files" (vm-first §3d) | deviates, **Your choice (open)** | the pin is a frozen page manifest copied at publish, not the workspace HEAD manifest |
| `runs.source` | extends | new value `card_refresh:<pinId>` |
| `SkillCard.tsx`, stored card events | used as is | the pin references `(runId, callId)` |
| `GET /v1/approvals` | used as is | Inbox tile |
| Schedules, 15-minute floor | used as is | timed refresh through the agent's schedule tools |
| Connectors D19 (cards live inside skills) | deviates, approved 8 Dec | Pages exist outside skills |
| Jig | unchanged | |

## 8. Phases

Split in two. Together the parts are bigger than L (store M, viewer S to M, dashboard and pins M, refresh S). Phase 1 alone gives lanes 3 and 4 the page read route they build on, so they can start earlier.

1. **Pages store and viewer**: page_publish, CAS page manifests, page routes, card event, card in chat, document and deck viewer with print. Size M. Depends on lane 1's cleaner, frame and runtime.
2. **Dashboard, pins and refresh**: pins table and routes, `/dashboard`, pinned skill tool cards, Inbox tile, card refresh runs with the cap. Size M. Depends on phase 1.

## 9. Questions

1. Add page_publish, the page routes and the pin routes as listed in §4? **Your choice (open).** Recommended: yes.
2. Store a version as a pin with no copy in vamd? **Your choice (open).** Recommended: copy only the page's own files at publish into the CAS as one page manifest, with no bytes in SQLite. The workspace can always change under a viewer, so this is the only stable pin.
3. Add the card refresh run type? **Your choice (open).** Recommended: yes, `card_refresh:<pinId>`, 4 per card per hour.
4. Versions kept per page? Recommended: the newest 20.
5. Who owns a page? Recommended: the person whose run made it; the agent is shown as the maker.
6. Default refresh? Recommended: on click, and on open when the tile is older than 30 minutes. Timed refresh only if the person asks the agent for a schedule.
7. Publish reads from the newest turn commit, so a file written in the same step cannot be published yet. **Your choice (open), found in design.** Recommended: accept it, with a clear `page_not_saved` error. The other option, a new guest RPC that streams files to vamd, is a protocol change.
8. A "refresh every N" control on the tile would need vamd to create schedules for a person, which is a new path into the schedule broker. **Your choice (open), found in design.** Recommended: not now; use the agent's schedule tools.
9. Pin a tool card by storing its arguments copied from the thread log, and read IR and data from the stored event. **Your choice (open), found in design.** Recommended: yes. It needs no new table beyond pins.
10. Page key `(spaceId, path)` rather than an agent-supplied id? Recommended: yes. Refresh runs then need no id.

## 10. Please confirm

Please confirm the two phases and your answers to questions 1, 2, 3 and 7.

---

## Appendix: Code re-checked on main (VAM 193165b, Squrell-App d61e7f6)

| Cited | On main today | Note |
|---|---|---|
| `orchestrator/src/events.rs:28` `TYPE_OUTBOX_CARD` | same line | unchanged |
| `vam-spec/src/outbox.rs:62` `SHOW_JIGS = ["vam.progress"]` | same | unchanged |
| `orchestrator/src/outbox.rs:330-339` show refusal | same | |
| `outbox.rs:365-371` card payload | now 362-373 | small shift |
| `outbox.rs:454-460`, `:557-570` tool card | 454-460, 560-570 | still no tool args in the event |
| `outbox.rs:438` `append_card_event` → `workflow.rs:3134` `workflow_outbox` | present | card events are stored, but have no address |
| `host_tools.rs:624` `attach_show_card` with `verify_args` in scope | present | |
| `vam-storage/src/thread_log.rs:235` `ToolUse.arguments` byte-exact | present | source of tool card arguments |
| `vam-storage/src/workspace_read.rs:11`, `:136` | same | HEAD only, 32 MiB cap |
| `vam-storage/src/gc.rs:13-35` every manifest is a root | same | |
| `vam-storage/src/workspace.rs:1090` `prune_turn_copies` | present | turn copies are not stable pins |
| `vam-storage/src/image_read.rs:528`, `:600` walker, `only` set | present | |
| `orchestrator/src/turn_commit.rs:1-20`, `session_end.rs:11-15` | present | microVM HEAD is stale until the end; stop rolls back |
| `api/workspace_files.rs:168-203` download | `download_workspace_file` at 168; octet-stream attachment | unchanged; not reused for pages |
| `catalog.rs:912` `runs.source` | present | NULL, `broker:`, `delegate:`, `report:` today |
| `brokers/vam-schedule/src/broker.rs:45` 15-min floor | same | |
| `api/mod.rs:1921` `list_approvals` (owner's pending) | present | |
| `app_retention.rs:362` erase removes the workspace tree | present | |
| Squrell-App `src/routes/AppRoutes.tsx:152-155` index redirect; no dashboard | same | |
| `src/components/chat/jigs/SkillCard.tsx` | present | |
| `DashboardChatView.tsx:1000` SkillCard use | now `:1111` | moved |
| `src/utils/outbox.ts:103` `toolCardFrom`, `:153` dispatch | present | |

## Later, tracked

- Refresh with no VM or model (lane 6), and a tile "refresh every N" control.
- Viewers pinning shared pages; a "shared with me" list (after lane 3).
- Server-made PDF; fetching outside assets at publish.
- Push instead of polling; team dashboards; card templates; alerts.
- Per-user cap on refreshes across all cards; batching refreshes by Space.
- Raster re-encode to strip metadata.
- Measuring per-tile memory with many cards.
