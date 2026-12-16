# In-place page updates: design

Lane `feat/page-live-update` (VAM and Squrell-App). Part 2 of the approved scope [Live chat and smooth app pages](https://claude.ai/artifact/YavUHY3sHdovko4By7HzVt).

Status: APPROVED by Roshan, 16 Dec 2026. Written 15 Dec 2026, read against VAM `main` `920b09d` (rc.8) and Squrell-App `main` `f97db41`.

## 1. What it solves

After you press an app button, the page today is read again and the whole frame is rebuilt: the screen flashes, typed text and focus go, and it takes a second round trip. With this design the press answer already carries the new page, and the frame swaps its content in place, in about 0.1 to 0.3 s on a warm machine, with no flash.

Your approved choices this design builds on: the new bridge `render` message, and the rendered page on the calls answer (Roshan, 15 Dec 12:10Z).

## 2. How it works

```mermaid
flowchart TB
  PRESS["Owner presses a button in the page"] --> ACT["Frame sends bridge action, controls go busy"]
  ACT --> CALL["App: POST /v1/pages/{id}/calls"]
  CALL --> H["vamd runs the handler in the Space machine, as today"]
  H --> OK{"Handler said ok?"}
  OK -->|no| ERR["Answer: error, no page. App sends result ok=false, controls put back, message shown"]
  OK -->|yes| REL["vamd lets go of the Space's turn"]
  REL --> DRAW["vamd draws the page again: same drawing as a page open, with this call's state"]
  DRAW -->|drawn, under 1 MiB| ANS1["Answer carries page: version + clean page"]
  DRAW -->|failed, too big or too slow| ANS2["Answer without page"]
  ANS1 --> SAME{"App: same version and same CSS, title, fonts, assets as the frame shows? Newest press?"}
  SAME -->|yes| RENDER["App sends bridge render: new body, clickId, message if any"]
  RENDER --> SWAP["Runtime swaps the body in place, keeps screen, scroll and focus, frees the press"]
  SAME -->|no| GET["Fallback: read the page at once and rebuild the frame (Part 1 behaviour)"]
  ANS2 --> GET
```

```mermaid
sequenceDiagram
  participant F as Page frame (runtime.js)
  participant A as Squrell App
  participant V as vamd
  participant G as Space machine
  F->>A: action {name, values, clickId, state}
  A->>V: POST /v1/pages/{id}/calls (new Idempotency-Key)
  V->>G: RunAppHandler (inside the Space's turn)
  G-->>V: {ok: true, result, state}
  Note over V: turn released, then draw page with this state (5 s guard)
  V-->>A: 200 {callId, status, result, state, durable, page: {version, clean}}
  A->>F: render {clickId, body, message?}
  Note over F: swap body, restore screen, scroll, focus, show message if given
  F-->>A: size (auto height, as today)
```

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Pending: action sent, controls disabled
  Pending --> Swapped: render with this clickId
  Pending --> Restored: result ok=false
  Pending --> Freed: result ok=true (fallback path, frame then rebuilt)
  Pending --> Freed: 30 s with no answer (as today)
  Swapped --> Idle
  Restored --> Idle
  Freed --> Idle
```

Rules, in order:

1. Only a successful call (`status: ok`) gets a `page`. Errors are answered as today.
2. vamd draws after it lets go of the Space's turn, so drawing never holds up the next press. It uses the same drawing a page open uses (`read_app_rendered_guarded`), with the data a page open would get at that moment. When the call returned `state`, that state is used directly.
3. The app uses the `page` only when its version equals the version the frame shows and its CSS, title, fonts and asset list are unchanged. Only the body is swapped. Anything else falls back to read and rebuild.
4. Two quick presses: the app applies a page only from the newest press it sent. An older answer just frees its press with `result`.
5. The runtime keeps: the shown screen (if it still exists, else the first), the scroll position, and focus (the element with the same `id`, else the same `name`). The new body decides everything else, as a rebuild does today.
6. Pinned app cards (Part 1 phase LU1 gives them the runtime and the press handler) use the same path. Chat cards stay display-only tiles (only pages of kind `app` can act), and shared viewers never press, so neither renders.

## 3. Data

No new tables or columns. The `page` field is **not** stored on the call row: a replay of the same `Idempotency-Key` answers without `page`, and the app falls back to read and rebuild.

## 4. Interfaces

**`POST /v1/pages/{id}/calls`**, answer `AppCallResult` (200) gains one optional field:

| Field | Type | When |
|---|---|---|
| `page.version` | integer | The page version the call ran against. |
| `page.clean` | object | The clean page, same shape as `version.clean` on `GET /v1/pages/{id}`: `format`, `title`, `lang`, `css`, `body`, `assets`, `fonts`, `actions`, `warnings`. |

Absent when: the call was not ok, drawing failed or took over 5 s, the clean page is over 1 MiB, or the answer is a replay. No new errors, no new route, request unchanged.

**Bridge `render`** (app-to-frame, added to `spec/page/bridge.schema.json`, rate 5 a second):

| Field | Type | Notes |
|---|---|---|
| `vam`, `v`, `type` | `"bridge"`, `1`, `"render"` | |
| `body` | string, at most 1 MiB | The clean body after the app's own `prepareBody` (logo and asset URLs filled). |
| `clickId` | uuid, optional | The press this render answers. The runtime frees it, like an ok `result`. |
| `message` | string, at most 1024, optional | Written into the new `[data-vam-message]`, when the app shows one (Part 1 rule: errors only by default). |

**Runtime (`spec/page/runtime.js`)**: one new function, `render`. It parses the body with a `DOMParser` captured at boot, removes every body child except its own script, inserts the new nodes before the script, then restores screen, scroll and focus, re-syncs toggles and sortable headers, and frees the press. Bad input (not a string, over 1 MiB) is ignored.

**Squrell App**: `PageFrame` answers an action with `render` when `onAction` returns a usable `page`, else with `result` as today. `PageView` and `PinTile` pass the `page` from the calls answer. No built-in tools change.

## 5. Permissions and safety

- Who may press is unchanged: only the page owner (AP-R12). Viewers get no calls, so no `page`.
- The drawn page is the same cleaned output a page open returns, through the same cleaner. Nothing new reaches the frame that a reload would not show.
- The frame stays locked: the same CSP, `script-src` only the runtime hash. Markup in a swapped body cannot run script (parsed nodes are inert, inline handlers are blocked by the CSP).
- The runtime accepts `render` only from `window.parent`, as every app-to-frame message, and never reads page-shadowable names.
- Limits: 1 MiB for `page.clean` and for `body`; drawing has the existing 5 s guard; the call rate limit (30 a minute, burst 10) already bounds drawing.
- Receipt: unchanged. Calls already show on a live run's receipt (AP-R24); drawing is not an action.

## 6. Failure paths

| What happens | Result |
|---|---|
| Drawing fails or takes over 5 s | Answer without `page`, a warning in vamd's log; app reads and rebuilds. The call itself stays ok. |
| A newer page version was published mid-press | Version differs; app reads and rebuilds. |
| The page was deleted after the call | Drawing finds no page, no `page` field; the next read shows the missing page as today. |
| Older vamd without this field | App reads and rebuilds (Part 1 behaviour). |
| Older app with new vamd | Extra field ignored. |
| Runtime throws during the swap | It keeps the old body and frees the press; the next press or reopen shows the new data. |
| Machine crash, timeout, revoked agent, stopped Space | Answered as errors today; no `page`, no change. |
| App closes the panel before the answer | Nothing to render; the next open reads the page. |

## 7. What it changes in existing designs

| Item | Effect |
|---|---|
| Calls answer `AppCallResult` (design `pages-apps.md` 4.2, openapi) | Extends: optional `page`. Approved. |
| Bridge v1 (`page-protocol.md` 4.4, `bridge.schema.json`) | Extends: `render` message. Approved. |
| Bridge schema line "Anything else is bridge v2" | **Deviates, approved by Roshan (15 Dec):** keep `v: 1` and change the line to "new app-to-frame messages may be added; the frame ignores ones it does not know". |
| AP-R36 (press then re-read and rebuild) | Extends Part 1's new wording: render in place when the answer has a usable `page`, else read and rebuild. |
| AP-R35 (what data a page open draws) | Builds on: same rule, same drawing. |
| Page drawing `read_app_rendered_guarded` | Used as is. |
| Part 1 (`fix/app-live-ux`, design [Live chat and app page fixes](https://claude.ai/artifact/XcGThpKW1dFSHEsjjYZ2aZ)): runtime on pinned app cards (LU1), no 0.8 s wait | Builds on: this lane needs it merged to main first. |
| Runtime copy in Squrell-App (`src/pageframe/spec`, pinned digest) | Extends: re-vendored from VAM, digest updated. |

## 8. Phases

1. **PL1 Rendered page on the calls answer and bridge `render`** (VAM): calls answer carries `page`, runtime swaps a body in place, schema and openapi updated. Size M. Depends on nothing.
2. **PL2 Squrell App renders in place** (Squrell-App): re-vendor runtime, `PageFrame` sends `render`, side panel and pinned app cards use it, fallback kept. Size M. Depends on PL1 and on Part 1 phase LU1 (`fix/app-live-ux`) on main.

## 9. Questions

1. **Bridge version. ANSWERED (Roshan, 15 Dec 12:14Z): keep `v: 1`.** The schema says any new message is bridge v2. The app ships the runtime with itself, so both ends always match. Recommended: keep `v: 1`, add `render`, and change that line to "new app-to-frame messages may be added; the frame ignores ones it does not know".
2. **Size cap for the drawn page.** Recommended: 1 MiB; bigger pages fall back to read and rebuild.
3. **Keep typed text in other forms during a swap?** Recommended: not in the first cut (a rebuild loses it today too); a tracked follow-up.
4. **Outside actions (the confirm flow, OA-R6).** Recommended: leave them on read and rebuild in the first cut; a tracked follow-up.
5. **Where the design lives.** Recommended: `design/page-live-update.md` in VAM; PL1 spec in VAM `spec/features/page-live-update/`, PL2 spec in Squrell-App `spec/features/page-live-update/`.

## 10. Approval

Approved by Roshan on 16 Dec 2026. Question 1 answered by him (keep bridge `v: 1`); questions 2 to 5 take the recommended answers. Carry-over from LU1: the PL1 spec adds a change row for AP-R36 to `spec/features/page-apps/1-page-apps.md` (an ok press answers without the ok-message text). PL2 spec includes a timing check: click to swapped page on a warm app under 0.3 s.
