# Design: in-loop triage

Status: **approved 2026-12-10** by the coordinator under the harness drive (all questions as recommended). The new receipt field `RunReceipt.triage` is a proto change and was approved by Roshan on 2026-12-11 (question 7).

Lane 11, branch `feat/triage` (VAM only). Spec code **TR**, specs at `spec/features/triage/`.
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw), lane 11 · plan: [Better VAM harness](https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q) (first cut: "a route line from the main model, in the same loop; a separate triage call only after a benchmark") · research: `resourceful-harness/research/3-reasoning-harnesses.md` F.2, open question 4.
Builds on lane 9 gap notes (design approved, GN1 releasing) and lane 10 judge and advisor (design approved, JA1 building). Code read on VAM main `cf9d10f`.

## 1. What it solves

Agents jump straight into tool calls. Nothing makes them first ask "should I do this myself, make something to look at, ask someone, hand it on, get a blocker fixed, or say no?", and nobody can measure whether they picked well.
This lane adds one small step at the start of a request: the main model picks a **route** and says why in one line, in the same loop. vamd records the pick as a host fact, so the receipt and the benchmark can score it.

## 2. How it works

```mermaid
flowchart TD
  S["Run starts, lever loop.triage on"] --> T["Guest offers choose_route; its route list holds only routes whose tools this run has"]
  T --> P["Static prompt gets 'Choosing how to help': call choose_route first, one line why"]
  P --> M["Main model reads the request, the tools and (if on) the capability map"]
  M --> C["choose_route {route, why}"]
  C --> G{"Guest check: route in the offered list, under 5 picks?"}
  G -->|"no"| E["Typed tool error naming the allowed routes; model picks again"]
  G -->|"yes"| V["vamd permission check (PEP): Cedar allows, host re-checks the closed list"]
  V --> R[("run_routes: one row per pick, route only, no text")]
  V --> L["Loop carries on in the same context"]
  L -->|"do"| D["Works with its tools"]
  L -->|"make"| MK["page_publish"]
  L -->|"ask"| AS["ask_user or ask_person"]
  L -->|"hand"| HD["delegate_run"]
  L -->|"unblock"| UB["propose_change"]
  L -->|"decline"| DC["task_complete saying what would make it possible"]
  D -->|"course changes, e.g. a denial"| C
  R --> RC["Receipt: first route, last route, picks"]
  R --> ST["TR3: status line and a 'declined' gap note"]
  R --> BN["TR2: route tasks in the benchmark score the pick"]
```

The route call is a normal tool call, so it reaches vamd at the permission check like `todo_write` already does (`security.rs:2085`). No wire change, no new route.

```mermaid
sequenceDiagram
  participant M as Main model
  participant G as Guest loop
  participant V as vamd (PEP)
  participant DB as vamd store
  M->>G: choose_route {route: "make", why: "they want a deck to look at"}
  G->>G: validate against offered routes, cap 5
  G->>V: permission check for choose_route
  V->>V: Cedar allows (own tool), closed-list check
  V->>DB: insert run_routes row (run, seq, route, turn)
  V-->>G: allow
  G-->>M: {"route": "make", "ok": true}
  M->>G: next tool calls (page_publish ...)
  Note over V,DB: Receipt reads run_routes when it is built
```

A run's route over time:

```mermaid
stateDiagram-v2
  [*] --> NoRoute
  NoRoute --> Picked: choose_route
  NoRoute --> Done: finishes without a pick (receipt shows none)
  Picked --> Picked: choose_route again (course change, up to 5)
  Picked --> Done: finish
  Done --> [*]
```

## 3. Issues found, and how this design fixes them

| Today | After |
|---|---|
| No route step at all. The loop goes straight to tools; the prompt never names asking, handing on, fixing a blocker or declining as choices (`instruction.rs` "How to act" lists only file and run tools). | One "Choosing how to help" section, listing only the routes this run can take, and a `choose_route` tool. |
| A route chosen in plain text can't be read reliably by the host, and Claude with thinking on can't be forced to call a tool first (forced `tool_choice` is refused with extended thinking). | A closed-schema tool, asked for by the prompt, not forced. A run with no pick shows "none" on the receipt, which is itself measured. |
| The benchmark scores only the end result; a task where the right answer is "ask" or "decline" has no score for the choice. | TR2 adds route tasks that score the pick from the receipt. |
| Declines leave no trace for the team. | TR3: a `declined` gap note (host fact, no model text). |

## 4. Data

**`run_routes`** (new, vamd SQLite, next to `run_models` and `run_decisions` in `run_facts.rs`; written only by vamd at the PEP):

| Field | Type | Meaning |
|---|---|---|
| `run_id` | TEXT | the run |
| `seq` | INTEGER | 1 to 5, order of picks |
| `route` | TEXT | closed list: `do`, `make`, `ask`, `hand`, `unblock`, `decline` |
| `prior_calls` | INTEGER | the other tool calls the run decided before this pick (0 = the pick came first); built as `prior_calls` instead of a turn number, because the PEP has no turn (TR1 spec change) |
| `picked_at` | INTEGER | seconds |

`PRIMARY KEY (run_id, seq)`. No `why` text: that stays in the run's transcript, like any tool argument. Rows go with the run's other `run_*` facts and with Space erase.

**Receipt**: new message `ReceiptTriage` on `RunReceipt` (next free field): `first_route`, `last_route` (strings, `""` when none), `picks` (count), `first_prior_calls`. Host facts only.

**Harness**: new lever `loop.triage` (bool, default `false`), left out of the stored record when off so older guests still read it.

## 5. Interfaces

### Built-in tool `choose_route` (TR1)

- Input: `route` (enum, built per run from the offered tools), `why` (string, at most 160 characters).
- Output: `{"route": "<route>", "ok": true}`.
- Side-effect class: read-only for the world (vamd writes one fact row; nothing else changes; asks nobody).
- Offered only when `loop.triage` is on. Listed in `app_surface.rs` `OWN_TOOLS`, so App switches never forbid it; switches narrow it instead, through the route list.
- Route list per run: `do` and `decline` always; `make` with `page_publish`; `ask` with `ask_user` or `ask_person`; `hand` with `delegate_run`; `unblock` with `propose_change`.
- Errors (typed, honest, harness decision 5): route not in this run's list ("route hand is not open here; open routes: do, make, decline"); over 5 picks ("route already chosen 5 times; carry on"); `why` missing or too long.

### Prompt section (TR1)

In the static block (it depends only on the tool list), under `## Choosing how to help`, about 80 tokens: "Before your first other tool call on a new request, call `choose_route` once: the best route and one line why. Routes here: (only the open ones, one line each). Call it again only if you change course, for example after a refusal." When the capability map (GN3) is on, the section points to it; the map itself is not changed.

### Status and gap notes (TR3)

- `GET /v1/runs/{id}/status` (exists, TB3) gains one fixed first line from `run_routes`, e.g. "Chose to make something to look at". No model, no text from the model.
- Gap notes (`gap_notes`, GN1) gain kind `declined` when a run's last route is `decline`. Subject empty, no text. The admin view shows "Agents declined N requests".

No new API routes. No wire change.

## 6. Permissions and safety

- A route grants nothing. Cedar still gates every tool the route leads to (harness decision 6). Picking `hand` does not open `delegate_run`.
- The guest builds the route list from the tools it was given, so a shared App with the answer preset only ever sees `do` and `decline` (plus `ask` if allowed). vamd re-checks the closed list; a guest cannot write a row with any other value.
- `why` is model text: never stored by vamd, never on the receipt, never in gap notes or memory (decision 9: the route is a host fact; memory is what people said).
- Limits: 5 picks per run; tool spec stays under 400 bytes; prompt section about 80 tokens.
- Receipt shows the route facts and that `loop.triage` was on.

## 7. Failure paths

| Case | What happens |
|---|---|
| Model never calls `choose_route` | Run works as today; receipt shows no route. TR2 counts this as a miss. |
| Model calls it late (after other tools) | Recorded with its `prior_calls`; the benchmark sees it was late. |
| vamd fails to write the row | Logged; the call is still allowed (as `mirror_todo_write`); receipt may show fewer picks. |
| Guest crash or park, then resume | Rows stay; the cap counts rows already written. |
| Agent revoked, Space deleted or erased | Rows go with the run's other facts. |
| Older guest with a newer vamd | Lever off by default and left out of the record, so nothing changes. |
| Gap notes (GN1) not on main when TR3 builds | TR3's gap-note half waits; the status line ships alone. |

## 8. What it changes in existing designs

| Design | Change | Mark |
|---|---|---|
| Harness (`harness.md`) | New lever `loop.triage` (off); default only after a benchmark row (decision 3) | extends |
| Harness "no second agent loop" | Same loop, one tool call | builds on |
| Task board (`task-board.md`, TB3 status route) | One more fixed status line | extends |
| Gap notes (lane 9) | New closed kind `declined`; capability map read by the prompt section | extends |
| Judge and advisor (lane 10) | Untouched. A separate triage call on the helper model, and three votes, stay later | builds on |
| App switches (`app-switches.md`) | `choose_route` joins `OWN_TOOLS`; switches narrow its route list | builds on |
| Receipt (`run-receipt.md`, `receipt.proto`) | New `ReceiptTriage` message, additive | extends: **Your choice** (proto field) |
| Memory rule (N0, N8) | Route outcomes are not written to memory | builds on |

No locked decision changes, no new API route, no guest and host wire change. One additive receipt proto field (question 7).

## 9. Outcomes

- With the lever on, every new request starts with one route and a one-line reason, at about 80 prompt tokens and one short tool call.
- The receipt says which route the agent took and when; the benchmark can score "did it ask, hand off or decline when it should have?".
- Shared Apps never see routes their switches forbid.
- Admins see how often agents declined.
- Nothing changes for runs with the lever off, which is every run until a benchmark row says otherwise.

## 10. Phases

| # | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| TR1 | Route tool and record | `loop.triage` lever, `choose_route`, prompt section, `run_routes`, `ReceiptTriage`, switch narrowing | S–M | main, after lanes 9 and 10 release |
| TR2 | Route tasks in the benchmark | Six mock-world tasks whose right route is do, make, ask, hand, unblock or decline; route score from the receipt; one paid row decides the default | S | TR1 |
| TR3 | Route in status and gap notes | Status first line; `declined` gap-note kind | S | TR1, GN1 on main |

Later, tracked: a separate triage call on the helper model (JA1 roles) with three votes; route shown in the Squrell App; the judge reading the route; route outcomes into memory (N8, memory Part 4).

## 11. Questions

1. **Tool or plain text line?** Recommended: **a tool** (`choose_route`), not forced. The host reads it at the permission check with no wire change, and it lands on the receipt. A text line can't be read reliably.
2. **Force it on turn one with `tool_choice`?** Recommended: **no.** Claude refuses forced tool choice with thinking on (HB1 turned thinking on). Ask in the prompt and measure misses.
3. **Lever off until a benchmark row?** Recommended: **yes**, per harness decision 3. The paid row (Haiku 5.5 and one open-small model) runs on Roshan's Mac when TR2 is built.
4. **Store the `why` line?** Recommended: **no.** It stays in the transcript; vamd keeps the route only.
5. **Cap picks at 5 per run?** Recommended: **yes**, enough for real course changes.
6. **`declined` as a gap-note kind?** Recommended: **yes**, in TR3, with no text.

7. **By name (Roshan): add `RunReceipt.triage` (`ReceiptTriage`: first route, last route, picks, first turn) to the receipt proto?** Recommended: **yes.** It is additive, host facts only, and the benchmark reads the route from the receipt. Without it the route shows only in the status line and `run_routes`.

## 12. Please confirm

Confirm this design and its three phases, TR1 to TR3, so `/spec triage TR1` can be written. Builds wait until lanes 9 and 10 are on main.
