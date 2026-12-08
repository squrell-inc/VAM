# Lane 6: Action to VAM (design)

Branch `feat/page-actions` in VAM and Squrell-App. The spike (6a) can start now, beside lane 1.

## 1. What it solves

A pinned card made from a read-only connector tool refreshes by vamd re-running that one stored call, with no machine and no model. A button whose effect lands on an outside system runs after a confirm drawn by the app, inside the page's live session, through the normal policy path.
Scope: https://claude.ai/artifact/3zqMaEt9D4nEsUMDi2J5M3

## 2. How it works

**The gap on main (re-checked).** Every policy fact is keyed by a session id: the host tool catalog (`session_tool_catalog`, read by `get_tool`), tool targets, the Cedar policy built by `resolve_session_policy(store, session_id, …)` (playbook overlay and advanced refs are per session), the signing key, budget and audit ledger in `SessionSecurityContext`. `brokers.rs:668` builds that context from store rows only, with no VM call. The call itself is already host-side: `invoke_mcp_tool(store, vault, connection_id, tool, args, caller_user_id, run_id, …)` needs no session, and brokers already have a session-less entry, `invoke_admitted`, which refuses web-labelled brokers. Tool class: MCP tools default to class 3 (write) until the connection owner confirms `readOnlyHint`; broker exports carry `side_effect` in the approved manifest.

**Judgement.** The gap is policy, not the call. Medium: if the session catalog and targets can be written for an agent with no workspace or VM, a VM-less "host session" reuses the whole chain (S to M). If they are tied to session start and materializing, a narrow host rule is needed instead (M to L, and a harder security review). The spike decides. A second, smaller gap: nothing on main sends a tool call into a live session except the guest. vamd calling `handle_tool_intent_request` and then the host tool in process is possible, and the spike proves it.

**Spike first, as its own phase (6a), beside lane 1.** It gates 6b, its answer changes 6b's size, and it needs nothing from lanes 1 to 4.

```mermaid
flowchart TB
  subgraph R["Refresh with no machine"]
    P["Pin from a read tool call (lane 2 pin record)"] --> CS["App shows consent, host words"]
    CS --> SC[("pin_stored_calls row")]
    T["Open, click or timer in the app"] --> RR["POST pins/ID/refresh"]
    RR --> G1{"Floor, caps, still read, still your connection, agent allows"}
    G1 -->|"no"| OLD["Card keeps old data, says why"]
    G1 -->|"floor not passed"| FR["Return cached data"]
    G1 -->|"ok"| HS["Host session policy check (spike)"]
    HS --> CALL["invoke MCP tool or broker export as pinning user"]
    CALL --> NEW["Result stored, card re-rendered"]
    CALL --> REC1["Record: refresh"]
  end
  subgraph A["Button with an outside effect"]
    B["Button: bridge action name and values"] --> ST["POST actions/NAME/start"]
    ST --> LK{"Declared outside action in pinned manifest?"}
    LK -->|"no"| X["Refused"]
    LK -->|"yes"| CF["App draws confirm, wording from vamd"]
    CF -->|"cancel"| NO["Nothing sent"]
    CF -->|"confirm"| LS["Space live session, started if needed (lane 4)"]
    LS --> PO{"Normal tool intent policy"}
    PO -->|"authorized"| EX["Host runs tool, effect journal"]
    PO -->|"suspended"| AP["Approval request, runs on approve"]
    PO -->|"denied"| DN["Denied, shown on page"]
    EX --> REC2["Record: outside_action"]
  end
```

```mermaid
sequenceDiagram
  participant P as Page frame
  participant A as Squrell-App
  participant V as vamd
  participant S as Session policy
  participant C as Connector
  P->>A: bridge action name, values
  A->>V: POST actions/NAME/start
  V-->>A: confirm_id, confirm wording
  A->>A: draw confirm
  A->>V: POST actions/confirm/ID decision=confirm
  V->>S: ToolIntentRequest from host, caller = owner
  S-->>V: AUTHORIZED with capability token
  V->>C: tool call with idempotency key
  C-->>V: result
  V-->>A: status done, summary
  A-->>P: bridge action result
  Note over A,C: Refresh path
  A->>V: POST pins/ID/refresh trigger=timer
  V->>V: floor, class, connection, consent checks
  V->>S: host session check for read tool
  V->>C: tools/call as pinning user
  C-->>V: result
  V-->>A: status refreshed, data
```

```mermaid
stateDiagram-v2
  [*] --> Eligible: pin carries a read host tool call
  Eligible --> Active: owner consents
  Active --> Active: refresh ok or floor
  Active --> Stopped: class now write, connection gone, agent lost tool
  Stopped --> Active: owner consents again
  Active --> [*]: consent withdrawn or unpinned
  Stopped --> [*]: unpinned
```

Action states: `awaiting_confirm` then `cancelled`, `expired` (5 min), `denied`, `pending_approval`, `done` or `failed`.

## 3. Data

| Table / field | Type | Written by |
|---|---|---|
| **`pin_stored_calls`** (new) | | vamd |
| `pin_id` | TEXT PK, FK lane 2 pins | consent route |
| `user_id` | TEXT, the pinning person | consent route |
| `agent_urn` | TEXT, agent that made the card | consent route, from pin |
| `source` | TEXT `mcp` or `broker` | consent route |
| `connection_id` / `broker_id`, `tool` | TEXT | consent route, from pin |
| `args_json`, `args_digest` | TEXT, digest SHA-256 | consent route, from pin (lane 2 stores args) |
| `timer_minutes` | INTEGER null, at least the floor | consent route |
| `state`, `stopped_reason` | TEXT | consent and refresh routes |
| `consented_at`, `last_call_at`, `last_ok_at` | INTEGER ms | routes |
| `last_result_json` | TEXT, at most 256 KiB, redacted | refresh route |
| `calls_this_hour`, `hour_started_at` | INTEGER | refresh route |
| **Lane 4 call records**, new kinds | `refresh`, `outside_action` | vamd |
| **`page_action_confirms`** | none: kept in the call record row with `status=awaiting_confirm`, `confirm_id`, `expires_at` | start route |

## 4. Interfaces

Errors use the existing body `{code, message, retryable}`.

**`GET /v1/pins/{pin_id}/stored-call`** → `{state: "eligible"|"active"|"stopped"|"not_eligible", reason?, tool_label, connection_label, timer_minutes, floor_minutes, last_ok_at}`. 404 `NotFound` if the pin is not the caller's. The app builds the consent text from these labels: "Keep this card fresh by reading *list_issues* from **your** Linear."

**`PUT /v1/pins/{pin_id}/stored-call`** `{consent: true, timer_minutes: null|int}` → 200 same shape, `state: "active"`. Errors: 400 `InvalidArgument` (timer below floor); 409 `FailedPrecondition` with reason `not_read_only`, `not_host_tool` (guest REST connector, builtin), `connection_not_yours`, `needs_reauth`, `no_tool_call`.
**`DELETE /v1/pins/{pin_id}/stored-call`** → 204.

**`POST /v1/pins/{pin_id}/refresh`** `{trigger: "open"|"click"|"timer"}` → 200 `{status: "refreshed"|"fresh"|"kept", reason?, data, data_at, next_allowed_at}`. `fresh` = floor not passed, cached data. `kept` reasons: `tool_not_read`, `connection_gone`, `needs_reauth`, `agent_lost_tool`, `agent_access_revoked`, `broker_disabled`, `tool_error`. 404; 409 `FailedPrecondition no_stored_call` (lane 2's agent-run refresh is the fallback); 429 `ResourceExhausted` with `Retry-After` for the per-person hourly cap.

**`POST /v1/pages/{page_id}/actions/{name}/start`** `{values: {...}, idempotency_key}` → 200 `{confirm_id, expires_at, confirm: {action_label, tool_label, connection_label, effect: "write", args: [{name, value}]}}`. `action_label` is the agent's text and is shown quoted; all other lines are vamd's. Errors: 403 `PermissionDenied` (not the owner); 404 (page, or action not declared as outside); 400 `InvalidArgument` (values fail the declared shape or the tool's input schema, over 16 KiB); 409 `FailedPrecondition` (`connection_gone`, `needs_reauth`, `not_host_tool`); 429.

**`POST /v1/pages/{page_id}/actions/confirm/{confirm_id}`** `{decision: "confirm"|"cancel"}` → 200 `{status: "done"|"cancelled"|"pending_approval"|"denied"|"failed", approval_request_id?, result_summary?, record_id}`. Errors: 404 unknown; 410 `Gone` expired; 409 already decided.

**Manifest entry (lane 4 owns `app.json`; this lane defines `outside_actions`):**

```json
{ "outside_actions": [ {
  "name": "mark_done", "label": "Mark ticket done",
  "tool": { "connection": "linear", "name": "save_issue" },
  "args": { "id": "{issue_id}", "stateName": "Done" },
  "values": { "issue_id": { "type": "string", "max_length": 200 } } } ] }
```

`tool` is `{connection, name}` (MCP) or `{broker, name}` (broker export). A `{value}` slot must be a whole string value; no partial text joins. An outside action name may not equal an own-data action name.

**Bridge v1 (lane 1) messages used:** `action` (name and values, same as lane 4), `action-result` (status and summary), `card-data` (new data for a pinned Page card).

**Built-in tools:** none.

## 5. Permissions and safety

- Refresh: only the pinning person; always their own connection, never the author's. Shared viewers see the owner's last data (lane 3).
- Each refresh re-checks, in order: consent active; args digest unchanged; tool still read class (MCP owner class 1, or broker `side_effect` read); connection visible to the caller, connected, not `needs_reauth`, and its `ask_tools` does not name the tool; broker approved, enabled, not web-labelled, not `host_only`; caller still has access to the agent; the agent's current policy allows the tool with no ask (host session from 6a); floor and caps. Any failure: `kept` with the reason, no vendor call.
- Limits (node settings): floor 5 min between vendor calls per pin, all triggers (`VAMD_PIN_REFRESH_FLOOR_SECS=300`); 120 vendor calls per person per hour; result at most 256 KiB; vendor timeout as the connection's.
- Output: the same secret redaction as `invoke_mcp_tool`; shown as data in a host card or a locked frame, never read by a model.
- Actions: owner only. Only names declared in the **pinned** version's manifest. Always confirmed, no "do not ask again". Confirm wording is vamd's, with the agent's label quoted. Policy runs as for any tool call: deny is shown, ask raises a normal approval. Write calls go through the effect journal with an idempotency key from `confirm_id`, so a retry never sends twice.
- Record per refresh and per action (lane 4 call records): pin or page, tool, connection, args digest, trigger, status, reason, bytes, time. Actions also leave the normal decision row and journal row, so they appear on the session's receipt.

## 6. Failure paths

| Case | Result |
|---|---|
| Tool class changes read to write | Stored call `stopped`, card says so; new consent needed |
| Connection deleted or needs sign-in | `kept`, card says "reconnect"; state stays active for `needs_reauth`, stopped for deleted |
| Agent revoked or tool removed from its permissions | `kept` `agent_access_revoked` or `agent_lost_tool` |
| Vendor timeout or error | `kept` `tool_error`; counts toward the cap |
| vamd restart mid-refresh | Nothing to resume; next trigger retries |
| Confirm not answered | `expired` after 5 min, nothing sent |
| Session cannot start for an action | `failed`, nothing sent |
| VM crash after send | Journal row is `sent`; outcome reconciled as for any write; never re-sent blindly |
| Approval denied or times out | `denied`, record updated |
| Page or Space deleted | Pins and stored calls go with lane 2's delete; open confirms fail 404 |

## 7. What it changes in existing designs

| Item | Builds on / extends / deviates | Note |
|---|---|---|
| Tool intent, policy, approval (`security.rs`, `host_tools.rs`) | Extends | Host-started calls in a live session; a read check with no VM (host session). **Your choice (open)** |
| MCP invoke, broker `invoke_admitted` | Used as is | |
| Tool classes, raw MCP as write until confirmed | Used as is | |
| Effect journal | Used as is | Key from `confirm_id` |
| Lane 2 pins and agent-run refresh | Builds on | Stored-call refresh first; agent run stays the fallback |
| Lane 2 "no data store for card contents in vamd" | Deviates | `last_result_json` on the stored call. **Your choice (open)** |
| Lane 4 manifest, call records, session lifecycle | Extends | `outside_actions`, two record kinds, action uses the live session |
| Jig rule 3 | No change | Not Jig |

## 8. Phases

1. **6a Spike: policy with no session.** Answers: can a VM-less host session give a policy decision for one read MCP tool and one read broker export, and can vamd send a host-started call through a live session's intent path? Timings, list of session assumptions, go or fallback. S (2 to 3 days). Depends on nothing; beside lane 1.
2. **6b Stored-call refresh.** Consent, refresh route, floor and caps, records, card re-render. M (M to L if 6a picks the narrow rule). Depends on 6a, lane 2 pins.
3. **6c Outside-effect actions.** Manifest entry, start and confirm routes, host confirm, live-session run, records. M. Depends on 6a, lane 4 (manifest, call path, lifecycle), lane 1 bridge.

Split because the spike gates the rest, 6b needs only lane 2 and can ship before lane 4 lands, and together the lane is larger than L.

## 9. Questions

1. Allow vamd to re-run a stored read-only call with no session, agreed once at pin? **Your choice (open).** Recommended: yes, after the spike.
2. Add the refresh route and the action routes? **Your choice (open).** Recommended: yes, shapes as in section 4.
3. Always confirm outside effects, with no "do not ask again"? **Your choice (open).** Recommended: yes for this cut.
4. Floor for timed refresh? Recommended: 5 minutes, a node setting, applied to all triggers.
5. Tool changes read to write? Recommended: refresh stops and the card says so.
6. Store the last refresh result in vamd (`last_result_json`), against lane 2's "no card contents in vamd". **Your choice (open), found in design.** Recommended: yes; writing into the workspace would clash with live sessions.
7. Consent routes `GET/PUT/DELETE /v1/pins/{pin_id}/stored-call`, not in the scope's list. **Your choice (open), found in design.** Recommended: yes.
8. Timer runs in the app while the dashboard is open, not in vamd. Recommended: yes for this cut.
9. Spike fallback if no host session: narrow host rule, or keep refresh on agent runs. **Your choice (open).** Recommended: decide on the spike note.
10. If lane 2 already defines `POST /v1/pins/{pin_id}/refresh`, one route chooses stored call or agent run. Recommended: yes, shared with lane 2.

## 10. Please confirm

Please confirm questions 1, 2, 3, 6, 7 and 9, and that the spike runs now beside lane 1.

## Appendix: Code re-checked on main (VAM 193165b, Squrell-App d61e7f6)

| Cited | On main today | Note |
|---|---|---|
| `vam-runtime/src/exec.rs:582` cleared env | `crates/vam-runtime/src/exec.rs:582` `cmd.env_clear()` | Same |
| `orch/host_tools.rs:2093-2114` `invoke_mcp_tool` | `crates/vam-orchestrator/src/host_tools.rs:2221-2257` | Moved |
| `security.rs:306-318` session policy | `security.rs:313-327` `resolve_session_policy`; context `:687-757`; intent `:1177` | Moved |
| `orch/mcp_registry.rs:1710-1714`, `:2030-2035` | `MCP_SEEDED_SIDE_EFFECT = 3` at `:1714`; `mcp_tool_side_effect` `:2030-2035` | Same |
| `mcp_registry.rs:1960-1973` read hints | Same; owner accept at `:3065` | |
| `mcp_registry.rs:2117-2131` visible connection | `:2117` | Same |
| not cited before | `hsp_registry.rs:324` `invoke_admitted` (no session, web refused) | Precedent for 6a |
| not cited before | `brokers.rs:668` builds `SessionSecurityContext` from store rows; `session.rs:742` `get_tool` by session | Core of the gap |
| not cited before | `host_tools.rs:3092` checks args against the pinned tool snapshot | Reused for action args |
| Intent and execute protocol | `proto/vam/v1/vsock_rpc.proto:332-348` (AUTHORIZED, SUSPENDED, token), `:247` `ExecuteHostToolRequest` | |
| Linear tool classes `spec/connectors/linear.json:19-22` | File present | Not re-read line by line |
| Squrell-App `SkillCard.tsx`, `HitlActionCard.tsx` | `src/components/chat/jigs/SkillCard.tsx`, `src/components/chat/HitlActionCard.tsx` | Confirm UI pattern to copy |

## Later, tracked

- Server-side timer when no dashboard is open; push channel.
- Viewer refresh with the viewer's own connection.
- Refresh for guest REST connectors (Microsoft 365 style).
- "Do not ask again" for chosen outside actions.
- Actions run in a host session with no VM.
- Refresh history route per pin.
