# Ledger as views: one record of the work, a host note, and job mode

Lane 14 of the Better VAM harness programme, the last one. Branch `feat/ledger-views`. Spec code `LV`.
Scope: approved by Roshan 2026-12-09 (scope page "Better VAM harness: scope", lane 14, size L;
choices H1, H2, H5, N0, N6, N9). Research: project files `resourceful-harness/research/3-reasoning-harnesses.md`
("ledger machine"), `2-context-tokens.md` §7.2, `7-plan-review-and-memory.md` §2.3 and §3.
Read against VAM main `19c65f67` (lanes 1 to 13 all on main). Approved 2026-12-11 under the harness drive; question 1 (proto lane value) goes to Roshan before LV3.

## 1. What it solves

What happened in a task is spread over ten host tables, and nothing reads them as one record. So a run
cannot be exported for grading, the model's view of its own plan is a note the guest writes, and long
tasks keep one growing transcript until compaction loses things. This lane reads the existing records
as one **ledger** (ids, never copies of text), puts it in the run export, lets vamd write the plan note
the model sees, and adds **job mode**: long tasks done one step at a time in a fresh context.

The rule it rests on (harness decision 9, N0): **the ledger is what happened in this work, written by
vamd, and pushed to the model; memory is what a person said, and the model must ask for it.**

## 2. How it works

```mermaid
flowchart TD
  subgraph REC["Records vamd already keeps (no new store)"]
    R1["run_routes: triage route"]
    R2["run_plans: plan steps, assignee, link"]
    R3["run_decisions + denials: Cedar calls"]
    R4["effect_journal: side effects"]
    R5["gap_notes, background_jobs, run_suspend"]
    R6["receipt: judge verdict, model rows"]
  end
  REC --> V["LV1 ledger view: typed items, ids and digests, read on demand"]
  V --> E["Run export: ledger.json added to the evidence pack (existing route)"]
  V --> N["LV2 host note: vamd's inference broker adds a plan note at the tail (switch, off)"]
  N --> M["Model (main role only)"]
  V --> J["LV3 job mode: one fresh context per plan step (switch, off, bench first)"]
  J --> M
  M -->|"memory only when the model asks"| MB["vam.memory broker"]
```

**LV1, the view.** A host module reads the records above for one run and returns a list of typed items
in time order. Each item points at its source row; text stays in that row. Because nothing is copied,
erase and Space delete already reach the ledger, and nothing can drift.

**LV2, the host note.** Today the guest writes the todo recitation and vamd checks its shape. With
`context.ledgerNote` on, vamd's inference broker builds the note itself from the ledger and the live
plan rows, and adds it as the last message on the note lane of each main-role request. It is never stored
and sits after the moving cache mark, as the recitation does today. The guest is unchanged; when the switch
is on, `reciteTodo` resolves to off so there is never two notes.

```mermaid
sequenceDiagram
  participant G as Guest loop
  participant B as vamd inference broker
  participant L as Ledger view (LV1)
  participant P as Provider
  G->>B: model request (main role)
  B->>L: items for this run + live plan rows
  L-->>B: plan, open waits, step results
  B->>B: render note (fixed lines, max 1.5 KB, no memory call)
  B->>P: request + note on the note lane
  P-->>B: reply
  B-->>G: reply (note not recorded)
```

**LV3, job mode.** With `loop.jobMode: long` (bench only at first), once the plan has at least 4 steps
assigned to the agent itself, the loop stops growing one transcript. Each step becomes a short **Act job**:
a fresh request made of the system blocks, the person's request, the plan note, and "do step N only, end
with one result line". The job's own turns go on a side lane of the thread log, so audit and run recall
still have them. Only the result line goes back onto the board (`todo_write` note). After the last step,
the existing judge (lane 10) checks the work. Triage (lane 11) and planning stay in the main loop.

```mermaid
stateDiagram-v2
  [*] --> MainLoop: run starts (triage, plan in the main loop)
  MainLoop --> MainLoop: short task or fewer than 4 own steps
  MainLoop --> ActJob: plan has 4+ own steps and jobMode long
  ActJob --> ActJob: next step, fresh context
  ActJob --> MainLoop: step failed twice (fall back, line on receipt)
  ActJob --> Judge: last step done
  MainLoop --> Judge: deliverable or multi-step plan
  Judge --> [*]: pass, or fail after one retry
```

## 3. Issues found (on main)

| Issue today | How the lane fixes it |
|---|---|
| No single record of a run's work; `evidence` has trajectory digests and denials only (`evidence.rs`) | LV1 view over ten tables; `ledger.json` in the same pack |
| The plan note the model sees is written by the guest (`thread_recorder.rs` recitation check), so a confused guest can drop or stale it | LV2: vamd renders it from host rows, behind a switch |
| Long tasks grow one transcript until compaction (`agent.rs` loop); rules and early steps get summarised away | LV3: each step gets a fresh, small context; the board carries the state |
| Plan says "a fourth store would drift and dodge erase" (review §3.4) | The ledger holds ids only; there is no ledger table |

## 4. Data

No new tables. The view reads:

| Item kind | Source | Fields in the item (no free text) |
|---|---|---|
| `route` | `run_routes` | seq, route, picked_at |
| `step` | `run_plans` | step_id, position, state, assignee, link_kind, link_id, version, digest of content |
| `decision` | `run_decisions` | seq, tool_name, disposition, deciding_scope, args_digest, approval id |
| `denial` | `denials` | id, reason code |
| `effect` | `effect_journal` | call_id, class, state, result_digest |
| `gap` | `gap_notes` | id, kind, reason code, hits |
| `background` | `background_jobs` | job_id, state, plan_step |
| `suspend` | `run_suspend` | state, created_at |
| `review` | receipt | judge verdict, judge and advisor call counts |
| `receipt` | `run_receipts` | generation, digest |

Each item: `{kind, ref: {table, key}, at, state, step_id?, digest?}`. The whole list has a sha256 digest.

New switches (vam-spec `Harness`), all off and left out of the record while off, like `capabilityMap`:
`context.ledgerNote` (bool) and `loop.jobMode` (`off` | `long`), plus `loop.jobMinSteps` (default 4).
Receipt gains `jobMode: {steps, fellBackAt}` when job mode ran. Written by vamd only.

## 5. Interfaces

- **No new routes.** `GET /v1/runs/{run}/evidence` and `vam evidence export` gain one file, `ledger.json`,
  listed in the pack manifest like the others. The pack's `files` map is already open-ended, so old
  readers ignore it. Still 409 while the run is in flight.
- **Host note** (LV2): fixed lines only, for example `Plan v3: 1 done Load ledger (self) | 2 doing Match
  invoices (self) | 3 waiting Finance check (ask_person) | Open: approval for send_email`. Step text comes
  from the plan row the model itself wrote; nothing else. Cap 1.5 KB; done steps drop first.
- **Job mode** (LV3): no new built-in tool. One new value in the existing context-hint lane enum
  (`context_hint::Lane::Job`, proto) so the host files job turns on a side lane, as it does for advisor and
  judge turns. Old guests never send it.

## 6. Permissions and safety

- The ledger grants nothing. Cedar still gates every call (harness decision 6).
- **Renderer rule (N6):** the note renderer may read only the ledger view and plan rows; it has no handle to
  the memory broker, and a unit test proves the module cannot reach it. No memory hit text, no brief.
- **Export (H5):** `ledger.json` carries ids, states and digests, never message, tool or memory text. A
  full-text export for training is not built; it needs an org opt-in later.
- Who may fetch the pack stays as today on the evidence route (unchanged).
- Job mode: Act jobs get no `memory` tool (only the main loop does), use the helper role's model if one is
  set (M1, H8), and keep one run id, one VM, one budget. Every model call is a row on the receipt.
- Shared Apps: `ledgerNote` and `jobMode` are not App switches in this lane; App keys cannot set them (A2).

## 7. Failure paths

| Case | What happens |
|---|---|
| A source table is missing or a row unreadable | Item left out; `ledger.json` has `"partial": true`. Export still succeeds. |
| Note render fails or plan is empty | No note on that request; the run goes on. |
| Crash or park mid-step in job mode | Resume reads the board: the `doing` step restarts as a fresh Act job; the effect journal stops repeat side effects (`effect_reconcile.rs`). |
| Suspend (lane 13) | Same as today; job state is the board, so nothing extra to snapshot. |
| Act job fails twice | Loop falls back to the main loop for the rest; `fellBackAt` on the receipt. |
| Agent revoked or Space deleted | Run stops as today. Space erase removes routes, plan rows, gap notes, suspend and background rows, so they leave the view; decisions, denials and effects stay as ids and digests only (no text). |
| Older guest with `jobMode` set | Guest rejects unknown field today, so vamd leaves it out unless the guest reports the LV3 version. |

## 8. What it changes in existing designs

| Design | Change | Mark |
|---|---|---|
| `harness.md` "No second agent loop" | Becomes "one loop; job mode for long tasks runs steps as fresh contexts inside it" | deviates, approved by Roshan as H1 |
| `harness.md` decision 9 (ledger and memory) | Cites LV1 as the ledger and N6 for the note | builds on |
| `task-board.md` later list "board as ledger items" | Done by LV1 | builds on |
| Todo recitation (`reciteTodo`, harness-basics) | Host note replaces it when on | extends |
| `run-receipt.md`, evidence pack | One file and one receipt field | extends |
| `judge-advisor.md`, `triage.md` | Used unchanged by job mode | builds on |
| Thread log lanes | One more side lane kind (`job`) | extends (proto enum value, see question 1) |

## 9. Phases

1. **LV1 Ledger view and export** (M): typed view over existing records, `ledger.json` in the evidence pack, docs. Depends on main.
2. **LV2 Host plan note** (M): `context.ledgerNote` switch, broker-rendered note under N6, replaces recitation when on. Depends on LV1.
3. **LV3 Job mode** (L): `loop.jobMode` switch (bench only), Act jobs on a job lane, fallback, receipt line, mock scenario, `harness.md` edit. Depends on LV1.

LV2 and LV3 can build in parallel after LV1. Both stay off by default. Later, tracked: one paid benchmark
row each on Roshan's Mac before any default flip; full-text training export with org opt-in (H5); a
person-facing ledger view in the app; separate triage job.

## 10. Questions

1. **(Roshan, by name)** Job mode needs one new value in the context-hint lane enum (proto). Is it covered by
   your H1 approval? Recommended: **yes**, and it is shown to you as a decision card.
2. Run export as a new file in the existing evidence pack, no new route? Recommended: **yes**.
3. Host note rendered in vamd's inference broker, so the guest needs no change? Recommended: **yes** (H2
   allowed a guest and host protocol change; this needs none).
4. Job mode only from 4 own plan steps? Recommended: **yes**, tunable by `loop.jobMinSteps`.
5. Release the lane to main once LV1 to LV3 are built, with both switches off, and run the paid rows later?
   Recommended: **yes**; paid runs need Roshan's word.
6. Branch name `feat/ledger-views` (the scope said `feat/ledger`)? Recommended: **yes**.

## 11. Please confirm

Please confirm this design so LV1's spec can start.
