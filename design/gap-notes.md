# Design: gap notes and the capability map

Lane 9, branch `feat/gap-notes` (VAM; Squrell-App for GN2). Spec code **GN**, specs at `spec/features/gap-notes/`.
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw) · plan: [Better VAM harness](https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q) (H6, H7, N5, N9 approved as recommended) · research: `resourceful-harness/research/3-reasoning-harnesses.md` F.2, `7-plan-review-and-memory.md`.
Code read on VAM main `b38f34d`, Squrell-App main.

## 1. What it solves

Nobody can see what agents were missing. When a run hits a refused tool, a blocked site, a missing secret or a loop, the fact sits in one run's events and is lost to the team. The agent also has no short, true list of what it can do, hand over or get fixed.
This lane makes vamd write a **gap note** from its own records whenever a run was held back, shows admins a ranked "What would have helped" list, gives the agent a **capability map** frozen for the run, and later lets the agent add its own note and ask for any public site for one task.

## 2. How it works

```mermaid
flowchart TD
  R["Run works in its VM"] --> D["Cedar or the egress proxy refuses: typed denial on policy.decided / egress.decided"]
  R --> L["Guest loop detector warns, or stops the run (loop_detected:, repair_budget_exhausted:)"]
  D --> E[("Run events and thread log in vamd")]
  L --> E
  E --> END{"Run reaches an end state"}
  END --> W["Gap-note writer in vamd: reads this run's records once"]
  W --> K["Maps each record to a closed kind: denial with a fix (or quota), loop_warning, loop_stop, repair_budget"]
  K --> T[("gap_notes: one row per run, kind, reason, subject. Host facts only, no model text")]
  T --> API["GET /v1/node/gap-notes: grouped, counted, node admins only"]
  API --> CLI["vam node gap-notes"]
  API --> APP["Squrell App: Org settings, What would have helped"]
  T -. "Space erase, 90-day sweep" .-> X["rows deleted"]
  S["Run starts"] --> CM["vamd builds the capability map from host facts, narrowed by App switches"]
  CM --> P["Per-run system block, frozen for the run (lever context.capabilityMap, off until a benchmark row)"]
```

Who writes what:

```mermaid
sequenceDiagram
  participant G as Guest (agent loop)
  participant V as vamd
  participant DB as vamd store
  participant A as Admin (CLI or app)
  G->>V: tool call
  V->>V: Cedar refuses, builds typed denial
  V->>DB: policy.decided with denial (today)
  V-->>G: refusal with denial
  G->>V: run result (FAILED, loop_detected: ...)
  V->>DB: run state, terminal (today)
  V->>DB: gap-note writer: insert rows (new, best effort, after commit)
  A->>V: GET /v1/node/gap-notes?from&to
  V->>DB: group by kind, reason, subject
  V-->>A: rows with counts, agents, last seen
```

The writer runs once per run, after the run's end state is committed, and never changes that end state: a failed write is logged and the run is untouched. Notes have no state of their own; they are facts that age out.

## 3. Data

**`gap_notes`** (new, vamd SQLite, written only by vamd's gap-note writer):

| Field | Type | Meaning |
|---|---|---|
| `id` | TEXT PK | `gn_` + random |
| `run_id` | TEXT | the run that was held back |
| `space_id` | TEXT, nullable | copied from the run, so Space erase can find the row |
| `agent_urn`, `agent_version` | TEXT | the agent |
| `kind` | TEXT | closed list: `denial`, `loop_warning`, `loop_stop`, `repair_budget` (GN4 adds `agent_note`) |
| `reason` | TEXT | for `denial`: the `DenialReason` name (`POLICY_RULE`, `EGRESS_RULE`, `SECRET_MISSING`, `CONNECTOR_NOT_CONNECTED`, `CONNECTOR_DISABLED`, `AGENT_NOT_GRANTED`, `VERSION_STALE`, `QUOTA`); empty otherwise |
| `subject` | TEXT, at most 253 bytes | the denial's subject (tool, host, binding, connector, agent) as the denial already cleans it; for loops a tool name only if the run advertised that tool, else empty |
| `fix_change` | TEXT | the denial's `FixChange` name, or empty when it had no fix |
| `hits` | INTEGER | how many times in this run (repeat refusals, loop warnings) |
| `created_at` | INTEGER | seconds |

`UNIQUE(run_id, kind, reason, subject)`. Index on `created_at`. No user id: the admin view counts agents and runs, never people.

GN3 adds no table: the map is a host-only run input, `capability_map`, like `hook_context` and `surface_note`.
GN4 adds `text` (at most 200 chars) and `source` (`host` or `agent`) columns.
GN5 adds `session_egress_allows` (`session_id`, `host`, `decided_by`, `created_at`), dropped at session end.

## 4. Interfaces

### Route (GN1) (Your choice)

`GET /v1/node/gap-notes?from=YYYY-MM-DD&to=YYYY-MM-DD&agent=<urn>`, org admins (`users:admin`, the Org settings scope), shaped like `GET /v1/node/model-usage`. Default range the last 30 days; at most 92 days.

Response `vam.v1.GetNodeGapNotesResponse`:

```json
{ "from": "2026-11-10", "to": "2026-12-10",
  "rows": [ { "kind": "denial", "reason": "EGRESS_RULE", "subject": "portal.vendor.com",
              "fixChange": "ALLOW_HOST", "runs": 7, "hits": 19, "agents": 2,
              "agentUrns": ["urn:vam:agent:..."], "lastSeen": "2026-12-09T14:02:00Z" } ],
  "totals": { "runs": 31, "notes": 44 } }
```

Rows sorted by `runs`, then `lastSeen`; at most 200 rows, `agentUrns` at most 5. Errors: 401 no auth, 403 not a node admin, 400 `invalid_range` (bad date, `from` after `to`, over 92 days).
CLI: `vam node gap-notes [--from] [--to] [--agent] [--json]`. If Roshan says no route, the CLI reads the node's store locally on the vamd host (same grouping), and GN2 waits.

### App (GN2)

Squrell App, Org settings, new tab **What would have helped**: the rows as a table with a fixed sentence per kind ("Agents were refused the site portal.vendor.com 7 times"), the fix name, agents, last seen, and a date range. Subjects are shown as text, never as links. Admins only; the tab is hidden for others.

### Capability map (GN3)

Host-only input `capability_map`, built by vamd at run start from host facts, at most 1.5 KB (about 400 tokens), rendered by the guest under `## What you can do here` in the per-run system block (after the pinned context, before the memory map). Lines, each present only when true:

- **Make:** card, document, deck or app (when `page_publish` is offered).
- **Hand over:** "Agents you can hand work to: N. Ask memory kind agents for the list." (when `delegate_run` is offered); "You can ask a person in your organisation" (when `ask_person` is offered).
- **Can do with a fix:** connectors the run's skills name that this person has not connected, secrets the run's skills declare that are missing, each with who can fix it, plus "propose_change asks for a change" when offered.
- **Not here:** families with no tool this run (web, run code, files, pages, hand-over, ask a person), and the App's switch limits when a surface is stamped.

Lever `context.capabilityMap` (bool, default `false`) in the `harness` struct; a profile turns it on only after a benchmark row (harness decision 3). Frozen: a fix approved mid-run does not rewrite it.

### Built-in tool `note_gap` (GN4, second cut)

`note_gap {wanted: string ≤ 120, why: enum[missing_tool, missing_access, missing_info, missing_skill, other], workaround: string ≤ 200}`. Side-effect class: read-only for the world (writes one row in vamd, asks nothing). Cap 3 per run; past it, a typed error. Behind lever `tools.noteGap` (default `false`). Returns `{"noted": true}`.

### Fix card for any public site, for this task (GN5, H7)

`propose_change {change: ALLOW_HOST, target: host, reason}` today accepts only hosts declared in the agent's skills. After GN5 it also accepts any public host name (DNS name, no IP literal, no `localhost`, `.local`, `.internal` or node-private suffix). Such a proposal is marked **this task only**, goes to org admins (not the member), and on approval vamd adds the host to `session_egress_allows` for this run's session; the egress proxy reads it next to the agent's rules; it ends with the session. Decide goes through today's `POST /v1/change-requests/{id}/decide`. Declared hosts keep today's lasting path.

## 5. Permissions and safety

- Only vamd writes gap notes (GN1-GN3). The guest cannot add, change or remove one; model and tool text never enters a note. The loop kinds count the fixed prefixes vamd already counts (`call_check.rs`), so a guest can at worst add a loop count to its own run.
- The admin route needs `users:admin` (org admins); others get 403. The view names agents and counts runs, never people.
- `note_gap` text (GN4) is untrusted: stored fenced, shown labelled "The agent said", plain text, no links, never sent to memory or any model. Lessons reach memory only as owner-approved `recipe` proposals through the review run (N5, memory M14).
- The capability map is presentation only (harness decision 6): Cedar still gates every call; a line in the map grants nothing. It carries no memory facts (decision 9): host truth only.
- GN5: only org admins approve; the allow lives for one session; the card names the risk ("this agent will reach this site until the task ends"); the receipt lists each task-only host; private and internal names are refused with `invalid_target` before a card is made. Rate limit as today (`denial_fix.rs` dedupe per requester and agent).
- Limits: one note per (run, kind, reason, subject); at most 64 notes per run (as `MAX_DENIAL_ROWS_PER_SESSION`); rows older than 90 days swept.

## 6. Failure paths

| Case | What happens |
|---|---|
| vamd crashes after the run ends, before the writer runs | That run's notes are lost. Accepted: notes are a signal, not a record; the run events stay. |
| Writer fails (disk, lock) | Logged; run state unchanged; no retry. |
| Run never ends (stuck, parked) | Notes appear when it ends; a stop or timeout is an end. |
| Agent revoked or deleted | Its notes stay until the sweep; the view shows the URN. |
| Space erased | Its notes are deleted with its other rows (`erase_space_rows`). |
| Person erase (memory M12, when built) | GN1-GN3 notes hold no person data. GN4 `text` joins the M12 hook. |
| Capability map over 1.5 KB | Lowest lines dropped ("Not here" first), never cut mid-line. |
| GN5 session ends before the admin answers | The card closes as expired; nothing is allowed. |

## 7. What it changes in existing designs

| Design | Change | Mark |
|---|---|---|
| Typed denials (`self-aware.md`, `denials.rs`) | Read as the main source of notes; no change to denials | builds on |
| Harness (`harness.md`) | New lever `context.capabilityMap` (off), later `tools.noteGap` (off); decision 9 cites the map as ledger | extends |
| Harness basics (per-run system block, HB2) | The map sits in the per-run block | builds on |
| Memory (`memory.md`, N5, N9) | No memory writes; agent note text joins the M12 erase hook | builds on |
| App switches (`app-switches.md`) | Map lists the stamped limits; shared Apps get `note_gap` only if the lever is on | builds on |
| Self-aware: `ALLOW_HOST` only for declared hosts | Any public host, this task only, org admin approves | deviates: approved by you as H7 |
| Model usage route pattern | New admin route beside it | extends: route is (Your choice) |

## 8. Phases

| # | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| GN1 | Host gap notes | `gap_notes` table, run-end writer, Space erase and sweep, admin route, CLI | S–M | main |
| GN2 | What would have helped | Org settings tab in Squrell App | S | GN1 |
| GN3 | Capability map | Host-built map in the per-run block, lever off; one paid benchmark row decides the default | M | main (HB2); parallel with GN2 |
| GN4 | Agent's own note | `note_gap` tool, cap 3, lever off, shown apart | S | GN1 |
| GN5 | Any public site, this task | `propose_change` ALLOW_HOST for public hosts, admin approves, session allow | M | GN1 |

GN1 is the simple first cut: no model change, no guest change.

## 9. Questions

1. **Add `GET /v1/node/gap-notes`, node admins only, for the admin view? (needs Roshan by name: new route)** Recommended: **yes.** H6 approved an admin view; this is the smallest route that serves it, shaped like `model-usage`.
2. Keep people out of gap notes (agent and run only)? Recommended: **yes.**
3. Sweep notes after 90 days? Recommended: **yes.**
4. Count loop warnings even though the guest writes them (vamd counts the fixed prefix, never copies text)? Recommended: **yes**, they are the loop signal the plan relies on.
5. Capability map off by default until one paid benchmark row on Haiku 5.5 (Roshan's Mac)? Recommended: **yes**; ask Roshan for the paid run when GN3 is built.
6. `note_gap` behind an off-by-default lever? Recommended: **yes**, until a row shows it helps.
7. GN5 approver: org admins only, per task? Recommended: **yes**, as H7 says.

## 10. Please confirm

Approved by the coordinator under the harness drive on 10 Dec 2026, questions 2 to 7 as recommended. Roshan approved question 1 (the route GET /v1/node/gap-notes) on 10 Dec 2026, so the `--local` CLI fallback was withdrawn. GN1 shipped.
