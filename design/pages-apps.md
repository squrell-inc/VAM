# Lane 4 design: App framework (Pages of kind app)

Branch `feat/page-apps` (VAM and Squrell-App). Scope: https://claude.ai/artifact/MKNBvocFDv2tCri6YjArxL
Code re-checked on main: VAM `193165b`, Squrell-App `d61e7f6`.

## 1. What it solves

An agent builds a small app (page + manifest + handler) in its workspace; the owner presses buttons in Squrell-App and the data changes, with no chat and no deployment.
vamd only checks and forwards each call; the logic runs once per call on the Space's machine, and others can copy the app as a template.

**Decided by Roshan 8 Dec (07:36Z):** app pages are written in **Blocks** (`page.blocks`) with the `page.json` manifest, compiled by lane 1. The handler, SQLite data and the call path below are unchanged.

## 2. How it works

```mermaid
flowchart TB
  B["Owner presses a button in the app page"] -->|"bridge: action"| SA["Squrell-App"]
  SA -->|"POST /v1/pages/{id}/calls"| GATE{"vamd gate"}
  GATE -->|"not owner, bad input, too big, too fast"| REF["Refused, call record written"]
  GATE -->|"ok"| MAN["Read page.json from the pinned page version"]
  MAN --> LIVE{"Live session on this Space?"}
  LIVE -->|"agent run live"| RUNS["Use the run's session"]
  LIVE -->|"app session live"| APPS["Reuse the app session"]
  LIVE -->|"none"| BOOT["Start app session from golden snapshot"]
  BOOT --> APPS
  RUNS --> RPC["vsock port 52: RunAppHandler"]
  APPS --> RPC
  RPC --> H["Handler runs once: stdin JSON, stdout JSON, no network"]
  H --> DATA[("App data folder, lane 5")]
  H --> SNAP["Guest writes state to the snapshot file"]
  H -->|"ok"| RES["Call record ok, state returned"]
  H -->|"error, exit code, timeout"| ERR["Call record error, nothing returned but the error"]
  RES --> SA
  ERR --> SA
  APPS --> IDLE["No call for VAMD_APP_IDLE_SECS"]
  IDLE --> END["Commit workspace, end session, lane 5 snapshot refresh"]
```

- The agent writes one app folder, e.g. `apps/petty-cash/`, holding `page.json`, the page, its CSS and assets, a handler in any language the image has, and the data folder.
- It publishes with lane 2's `page_publish` (kind `app`). The version pins the folder's files, except the data folder and the snapshot file.
- Opening the app needs no machine: vamd serves the pinned page (lane 2) and the current snapshot file from the committed workspace HEAD (§4.3).
- A press sends only the action name and the form values. vamd checks owner, caps and input fields against `page.json`, then forwards.
- vamd never reads the app's data and never runs its logic.

```mermaid
sequenceDiagram
  participant P as Page runtime (lane 1)
  participant A as Squrell-App
  participant V as vamd
  participant G as Guest runtime
  participant H as Handler
  P->>A: action {name, values, tickId}
  P->>P: show tick at once
  A->>V: POST /v1/pages/{id}/calls, Idempotency-Key
  V->>V: owner, caps, input check, write call record "running"
  alt no live session
    V->>V: start session from golden snapshot, wait for guest
  end
  V->>G: RunAppHandler {argv, cwd, stdin, timeout, snapshotPath}
  G->>H: spawn as uid 1000, no proxy env, stdin JSON
  H-->>G: stdout JSON, exit code
  G->>G: on ok with state, write snapshot file atomically
  G-->>V: RunAppHandlerResponse {exitCode, stdout, stderrTail, timedOut}
  V->>V: parse, cap, finish call record
  V-->>A: 200 {callId, result, state} or error
  A-->>P: actionResult or actionError
  P->>P: keep tick, or roll back and show error
```

App session states (a session that vamd started for a call, with no run):

```mermaid
stateDiagram-v2
  [*] --> Starting: first call, no live session
  Starting --> Ready: guest registered
  Starting --> Failed: boot error or node full
  Ready --> Calling: call admitted
  Calling --> Ready: handler done
  Ready --> Ending: idle for VAMD_APP_IDLE_SECS
  Ready --> Ending: a run starts in this Space
  Ending --> [*]: workspace committed
  Failed --> [*]
```

Call states: `running` -> `ok` | `app_error` | `failed` | `timeout`. A call refused at the gate is written as `refused` and never runs.

Rules:
- **One call at a time per Space.** Up to 4 more wait in order, each for at most 15 s; the next one is refused with 429 `app_busy`.
- **Agent run live in the Space:** the call goes into that run's session (the workspace lock allows one session). Nothing writes from outside the machine.
- **Run starts while an app session is live:** vamd lets the current call finish, commits and ends the app session, then boots the run as today. This costs one extra boot; adopting the session is in "Later".
- **Idle end:** `VAMD_APP_IDLE_SECS` (default 300), a node setting like `VAMD_SESSION_IDLE_TTL_SECS`. The app sweep only ends sessions with `origin = 'app'` and no run. Opens and stays also count as use (full-apps FA-R166); under 120, an open app sleeps between two stays, which come every 2 minutes.
- **Size:** an app session uses the same image and VM size as a run of the Space's agent (floor 2 vCPU, 512 MiB). It counts toward the node cap of 64 sessions.

## 3. Data

**Manifest `page.json`** (workspace file, written by the agent, read by vamd from the pinned version):

```json
{
  "v": 1,
  "format": "blocks/1",
  "page": "page.blocks",
  "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
  "actions": {
    "add_expense": {
      "input": {
        "amount": { "type": "number", "required": true, "min": 0 },
        "note":   { "type": "string", "maxLength": 200 }
      }
    },
    "delete_expense": { "input": { "id": { "type": "integer", "required": true } } }
  },
  "snapshot": "snapshot.json",
  "dataFolder": "data/",
  "effects": {}
}
```

| Field | Type | Rule |
|---|---|---|
| `v` | int | `1`. |
| `format` | string | `blocks/1` (decided 8 Dec). |
| `page` | path | Relative to the app folder; the Blocks file. Every action name a `Form` or `Button` uses must be in `actions`. |
| `handler.command` | string[] | argv, 1 to 16 items. First item is a program on the image PATH or a file in the app folder. No shell unless the agent names `sh`. |
| `handler.timeoutSecs` | int | 1 to `VAMD_APP_CALL_MAX_SECS` (default 30). Default 10. |
| `actions` | map | 1 to 32 names, `[a-z][a-z0-9_]{0,39}`. |
| `actions.*.input` | map | Up to 32 fields. `type`: `string`, `number`, `integer`, `boolean`, `date`. Optional `required`, `maxLength` (max 4000), `min`, `max`, `enum` (max 50). |
| `snapshot` | path | JSON file in the app folder, max 1 MiB. Optional. |
| `dataFolder` | path | **Slot for lane 5.** Lane 4 reads it only to leave it out of the version and the template copy. |
| `effects` | map | **Slot for lane 6** (actions that cross the boundary). Lane 4 refuses a non-empty map with `effects_not_supported`. |

`page_publish` (lane 2) with kind `app` checks this file and returns typed errors (`manifest_invalid` with a JSON pointer).

**Table `page_app_calls`** (new, written by vamd only):

| Column | Type | Note |
|---|---|---|
| `call_id` | TEXT PK | `pc_…` |
| `page_id`, `page_version_id` | TEXT | Lane 2 ids. |
| `space_id`, `session_id` | TEXT | Session may be NULL when refused. |
| `user_id` | TEXT | The caller (always the owner when it runs). |
| `action` | TEXT | |
| `idempotency_key` | TEXT | UNIQUE with `page_id, user_id`. |
| `input_sha256`, `input_bytes` | TEXT, INT | Input itself is not kept. |
| `status` | TEXT | `refused`, `running`, `ok`, `app_error`, `failed`, `timeout`. |
| `error_code` | TEXT NULL | e.g. `owner_only`, `handler_exit`. |
| `exit_code` | INT NULL | |
| `response_json` | TEXT NULL | Kept 24 h for idempotent replay, then set NULL. |
| `stderr_tail` | TEXT NULL | Last 4 KiB, owner only, kept 7 days. |
| `cold_start` | INT | 1 when this call booted the session. |
| `created_at`, `finished_at` | INT | Unix seconds. |

**Column `sessions.origin`** TEXT NOT NULL DEFAULT `'run'`, CHECK IN (`'run'`, `'app'`). Written by vamd at session start.

**Lane 2 page record:** needs field `template_scope` TEXT NULL (`'org'` or NULL), written by the owner via §4.4. Lane 4 asks lane 2 to add it.

## 4. Interfaces

### 4.1 Call an action: `POST /v1/pages/{pageId}/calls`

Scope `sessions:write`. Header `Idempotency-Key` required (same rule as `POST /v1/spaces`).

Request: `{ "action": "add_expense", "input": { "amount": 12.5, "note": "milk" } }`

Response 200:
```json
{ "callId": "pc_…", "status": "ok", "result": { "message": "Added" },
  "state": { "...": "page data" }, "coldStart": false, "durationMs": 140 }
```

Errors (VamError shape `{code, message}` plus `errorCode`):

| HTTP | `errorCode` | When |
|---|---|---|
| 400 | `idempotency_key_missing`, `input_invalid` | No key; a field missing, unknown, wrong type or out of range (`field` named). |
| 403 | `owner_only` | Caller is not the Space owner. |
| 403 | `agent_not_runnable` | The Space's agent can no longer be run by the owner. |
| 404 | `page_not_found`, `action_not_found`, `not_an_app` | |
| 409 | `idempotency_conflict` | Same key, different input hash. |
| 413 | `input_too_large`, `output_too_large` | Input over 64 KiB; handler stdout over 256 KiB. |
| 422 | `app_error` | Handler returned `ok: false`; carries `appCode`, `appMessage`. |
| 422 | `handler_exit`, `handler_bad_output` | Non-zero exit; stdout is not the contract JSON. |
| 429 | `rate_limited`, `app_busy` | Over the rate cap; queue full. `Retry-After` set. |
| 503 | `node_full`, `machine_unavailable` | 64 sessions in use; boot failed. `Retry-After` set. |
| 504 | `handler_timeout` | Killed at `timeoutSecs`. |

A retry with the same key returns the stored response (also for errors after the gate). A retry while the first is `running` waits for it.

### 4.2 Host-to-guest call: vsock method `RunAppHandler`

Same frame and `VsockEnvelope` as `ExecuteTask` on guest port 52 (`driver.rs` dial pattern).

- Request `RunAppHandlerRequest { argv[], cwd (app folder, inside workspace), stdin bytes, timeout, max_output_bytes, snapshot_path (optional) }`.
- Response `RunAppHandlerResponse { exit_code, stdout, stderr_tail, timed_out, snapshot_written, resource_usage }`.
- Guest reuses `exec.rs` subprocess code (uid 1000, `env_clear`, rlimits, Landlock, process-group kill on timeout) with two differences from `ExecuteTool`: **no proxy variables and no `VAM_SECRET_*` or placeholder variables**, and argv comes from the manifest, not the skills registry.
- On exit 0 with `ok: true` and a `state` object, the guest writes `state` to `snapshot_path` (temp file + rename).

### 4.3 Read the snapshot

Withdrawn (Blocks research, 8 Dec): no snapshot route. vamd reads the snapshot file itself when it renders the page for lane 2's page-version GET: from the workspace HEAD with no VM, or through the guest's in-process `read_file` builtin when a session is live for the owner, so it is fresh. With no snapshot the page shows its empty state.

### 4.4 Templates

| Route | Who | Request | Response | Errors |
|---|---|---|---|---|
| `PUT /v1/pages/{pageId}/template` | Page owner | `{ "scope": "org" }` | Page with `templateScope` | 404, 403 `owner_only`, 422 `not_an_app` |
| `DELETE /v1/pages/{pageId}/template` | Owner or `users:admin` | none | 204 | 404 |
| `GET /v1/page-templates` | Any user on the node | `pageSize`, `pageToken` | `{ templates: [{pageId, title, ownerName, agentUrn, updatedAt}], nextPageToken }` | none |
| `POST /v1/page-templates/{pageId}/copy` | Any user who may run the agent | `{ "label": "My petty cash" }`, `Idempotency-Key` | `{ spaceId, pageId }` | 404, 404 `agent_not_runnable` |

Copy = new Space for the caller (same `agentUrn`, `created_via = 'api'`), the app folder files from the template's **pinned version** written as the first commit, then a `page_publish` of the copy. Data folder starts empty; no snapshot file is copied. "Change this" is a normal `POST /v1/runs` on the new Space; Squrell-App only pre-fills the message. No route.

### 4.5 Handler contract

- stdin: `{ "v": 1, "action": "add_expense", "input": {…}, "callId": "pc_…", "now": "2026-12-08T10:00:00Z" }`
- stdout (one JSON object): `{ "ok": true, "result": {…}, "state": {…} }` or `{ "ok": false, "error": { "code": "…", "message": "…" } }`. `result.message` (max 200 chars) is shown as text.
- Exit 0 = read stdout. Any other exit = `handler_exit`. Killed at the limit = `handler_timeout`.
- cwd = app folder. Writes anywhere in the workspace are allowed (inside is free); only the data folder survives a stop (lane 5).
- No network, no secrets, no model, no tools. Time limit from `timeoutSecs`. Limits per process as `exec.rs` (30 s CPU, 1 GiB, 64 processes).

### 4.6 Showing new data (server render) and bridge messages

Changed by the Blocks research (approved 8 Dec 09:05Z). The runtime does **not** fill the page from state. After each action, and at open, Squrell-App reads lane 2's page-version GET; vamd renders the Blocks page with the newest snapshot and the app rebuilds the frame with `restore` (lane 1 §4.4), keeping the screen and scroll position. No new route.

- Frame to app: **action** (`name`, `values`, `tickId`).
- App to frame: **action result** (`tickId`, `message`), **action error** (`tickId`, `code`, `message`).
- Runtime: show a tick at once on press and roll it back on action error. All handler text is plain text, never HTML.
- vamd converts form string values to the manifest types (`"17"` to `17`) before its input check.
- `page.json` gains an optional `schema` (shape of `snapshot.json`); if absent the shape is inferred from `snapshot.json`. At least one must exist at publish.

## 5. Permissions and safety

- **Only the Space owner** may call. Org admins may not ("never run as another user"). Viewers get the snapshot only.
- The call runs with the owner's rights in the owner's Space. No other Space or user is reachable.
- vamd checks input types against the manifest; it never parses data or runs logic.
- Caps: input 64 KiB, stdout 256 KiB, stderr kept 4 KiB, snapshot 1 MiB, timeout max 30 s, rate 30 calls a minute per user per page (burst 10), one running per Space plus 4 waiting.
- **No network:** an app session's egress broker allows nothing (no egress grant). Inside a live run's session the handler gets no proxy env; a direct dial to the guest proxy is blocked only with Landlock network rules (see Q4).
- Errors and messages from the handler are shown as plain text by Squrell-App, under the frame (drawn by the app, never by the page).
- Template copy never carries the data folder or snapshot. Marking a template shows the owner the list of files that will be shared (drawn by the app) before it is set.
- Record: every call, refused or not, has a `page_app_calls` row. A call made inside a run's session is also listed on that run's receipt as "app call by owner, reported by the guest".

## 6. Failure paths

| Case | What happens |
|---|---|
| Handler times out | Process group killed; 504; page rolls back the tick. Data written before the kill stays (handler's own care, e.g. SQLite transaction). |
| Handler crashes or prints junk | 422 `handler_exit` / `handler_bad_output`; owner sees "Details" with `stderr_tail`. |
| Machine fails to boot | 503 `machine_unavailable`; session marked failed; next call tries again. |
| Guest dies mid call | Call `failed`; session ended by existing crash path; lane 5 keeps the data folder. |
| Node at 64 sessions | 503 `node_full` with `Retry-After: 10`. |
| vamd restarts | `running` rows older than start are set `failed`; app sessions are swept like any idle session. |
| Agent revoked or not runnable | 403 `agent_not_runnable`; the snapshot still opens. |
| Space or page deleted | 404; open sessions end through the normal path. |
| Owner stops a run that held app calls | Workspace rolls back to the last turn commit; only the data folder survives (lane 5). |
| Manifest changed but not republished | vamd uses the pinned manifest; the handler runs from live files. Agent republishes to change actions. |

## 7. What it changes in existing designs

| Item | Builds on / extends / deviates | Note |
|---|---|---|
| Guest port 52 RPC (`vam-runtime.rs:472`) | Extends | New method `RunAppHandler`. `ExecuteTool` stays as is. **Your choice (open)** (Q1). |
| `exec.rs` subprocess | Builds on | Same limits; a no-network, no-secret env. |
| Session start from golden snapshot (`manager.rs`) | Builds on | Used as is, with `origin = 'app'`. |
| Idle TTL (`ttl.rs`) | Extends | Second, shorter sweep for app sessions. |
| Workspace lock, one session per Space | Builds on | Calls join a live run's session. |
| Spaces (`spaces.rs`), `POST /v1/spaces` | Builds on | A template copy is a new Space of your own. |
| App meaning C1 (`vam-apps-spaces.md:834`) | No change | These are Pages of kind app. |
| Runtime placement rule (`agent-runtime.md:667`) | Deviates | A person's click reaches the machine through vamd. Approved 8 Dec. |
| Lane 2 page record | Extends | `template_scope` field; app version pins the app folder. |
| Lane 5 data folder | Depends | `dataFolder` slot; survives stop and crash. |
| Lane 6 | Leaves slot | `effects` map. |

## 8. Phases

1. **Page apps**: call route, `RunAppHandler`, app sessions with idle end, server render after each call, page error display and tick rollback, then template routes and "Use this" / "Change this" in Squrell-App. Size M. Depends on lane 1 (bridge v1, runtime state), lane 2 (page/version records), lane 5 (data folder).

One phase: templates are small (S) and need the call path to be useful; building them last in the same spec keeps one review.

## 9. Questions

1. Add the call route and the host-to-guest app call? **Your choice (open).** Recommended: yes, as a new method `RunAppHandler` rather than reusing `ExecuteTool`, because `ExecuteTool` passes proxy and secret variables and only runs registry tools.
2. One-shot handler per call first, long-running server later? **Your choice (open).** Recommended: yes.
3. Handlers get no network and no secrets in this lane? **Your choice (open).** Recommended: yes; outside effects go through lane 6.
4. How strictly is "no network" enforced when a call rides a live run's session? Recommended: add a Landlock network rule (ABI 4) that denies TCP connect for the handler, and refuse the call with `machine_unavailable` if the guest kernel lacks it. **Your choice (open), found in design.**
5. How long may a machine idle after the last call? Recommended: 300 s, node setting `VAMD_APP_IDLE_SECS`.
6. Add the template routes, with templates shared inside the org only? **Your choice (open).** Recommended: yes; marketplace later.
7. If an agent run is live in the same Space, do calls go into that session? Recommended: yes.
8. Snapshot route `GET /v1/pages/{id}/snapshot`. Withdrawn: replaced by server render through lane 2's page-version GET (Blocks research, 8 Dec).
9. New column `sessions.origin` and table `page_app_calls`. **Your choice (open), found in design** (the column). Recommended: yes.
10. Run start while an app session is live: end it first or adopt it? **Your choice (open), found in design.** Recommended: end and commit first; adopt later.
11. Which agent does a template copy use? Recommended: the template's `agentUrn`; refuse if the copier may not run it.
12. Ship app pages in the marketplace as a new catalog kind `page`? **Your choice (open).** Recommended: later, after this lane's handler contract exists; templates stay org-only here.

## 10. Please confirm

Please confirm this design for lane 4 and your answers to questions 1, 2, 3, 4, 6, 8, 9 and 10.

## Appendix: Code re-checked on main (VAM 193165b)

- **Moved:** `vam-runtime/src/bin/vam-runtime.rs` is now `crates/vam-runtime/src/bin/vam-runtime.rs`. `ExecuteTool` arm at `:509` (unchanged line). Dispatcher `match env.method` at `:472`; methods `Ping :473`, `ExecuteTask :627`, `CancelTask :693`, `Shutdown :747`, `ResumeFromSnapshot :794`. Listener port 52 bound at `:281`.
- **vamd never sends `ExecuteTool`.** Only `crates/vam-core/tests/integration.rs:341-355` does. vamd sends `ExecuteTask` (`crates/vam-orchestrator/src/driver.rs:145`), `Shutdown` (`:241`), `ResumeFromSnapshot` (`:356`), each by `host_dial(vsock_uds_path, 52)` (`:109`, `:224`, `:332`), one frame out, one frame back.
- `crates/vam-runtime/src/exec.rs:412` `execute_tool_subprocess_with_token`: args struct already goes to stdin as JSON (`:661-671`, `:778-783`); cwd is the workspace root (`:646-655`); `env_clear` (`:582`) but then sets proxy env (`:598-623`) and copies `VAM_SECRET_*` / placeholder vars (`:629-634`); tools resolve only via the skills registry or a fixed list (`:110-135`, `:556`). Default limits `:521-530`.
- `crates/vam-runtime/src/landlock.rs`: filesystem rules only; no network rules today.
- `crates/vam-orchestrator/src/api/mod.rs:621` `max_sessions: 64`, `:624` 512 MiB per session in the status figure.
- `crates/vam-orchestrator/src/vm_size.rs:13` sizes `2x512,2x1024,4x2048`; `golden.rs:16-17` 2 vCPU, 512 MiB.
- `crates/vam-orchestrator/src/manager.rs:1533-1549` second session boots cold when the golden CID is taken.
- `crates/vam-orchestrator/src/ttl.rs:1-17` idle TTL 24 h, durable-row query `:47-70`.
- `crates/vam-orchestrator/src/session_end.rs:11-15` stop rolls back to the last turn commit; other ends commit the live tree.
- `crates/vam-orchestrator/src/session.rs:1024` sessions table (no origin column).
- `crates/vam-orchestrator/src/spaces.rs:269` spaces table: one `owner_user_id`, `agent_urn`, `created_via`; `docs/api/openapi.yaml:3545` `workspaceId` = `spaceId`, `Idempotency-Key` on create.
- `crates/vam-orchestrator/src/api/run_start.rs:500-520` one live task per workspace (`inbox::admit`).
- `crates/vam-orchestrator/src/api/rate_limit.rs` per-key token buckets (pattern for the call cap).
- **Moved:** openapi is `docs/api/openapi.yaml`, not repo root.
- `design/vam-apps-spaces.md:834` C1 App = deployed agent (unchanged). `design/agent-runtime.md:667-685` IX.1 placement rule.

## Later, tracked

- Long-running app server in the guest, and live updates between two people.
- Viewer calls on shared apps; multi-user apps and shared data.
- A run adopting a live app session instead of ending it.
- Memory snapshot of an idle app session for faster wake; measure app-open and first-call time.
- Marketplace kind for app templates; template versions and "update my copy".
- Batch calls; per-action rate caps in the manifest.
