# Background agents (harness lane 7)

Status: approved (coordinator, under Roshan's harness delegation, 2026-12-10; questions 2 to 6 as recommended); question 1: Roshan chose Apply as a host step, Undo apply later (2026-12-10) · lane `feat/background-agents` (cut from `feat/task-board` until that lane is on main) · spec code `BG` · specs at `spec/features/background-agents/`
Read against VAM `feat/task-board` `7caedeb` (main `b38f34d` plus the task board).
Scope: [Better VAM harness: scope](https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw), lane 7, and the earlier [Background agents scope](https://claude.ai/artifact/HKGbjfUmEkQv2Tr2m8URmS) (approved: 2 live per Space, 4 per person, unreviewed copies expire after 7 days). Research: `resourceful-harness/research/5`.

## 1. What it solves

A long or side job fills the main thread's context and holds its Space, because a Space runs one live task at a time (Stop rolls the whole disk back, decision 12). A background agent takes the job to its own copy of the Space's files, in its own VM, and comes back with a review card. Nothing lands until the person presses Apply.

## 2. How it works

The trick that keeps it small: a copy of a Space is **a new hidden Space whose files start from the main Space's latest saved files**. Drive9 files are stored by content, so the copy costs nothing until the background agent changes a file. The background job is then an ordinary run in that hidden Space, so the one-live-task rule, turn commits, Stop and resume all work unchanged.

```mermaid
flowchart TD
  A["Main agent calls background_start {title, message, step?}"] --> P{"Person approves (normal approval card)"}
  P -->|deny| X["Tool result: not started"]
  P -->|approve| K{"Caps: 2 open per Space, 4 per person; not in an App Space; not from a child run"}
  K -->|over| X2["Tool error background_limit"]
  K -->|ok| F["vamd makes a hidden copy Space: same owner, agent, version; files = main Space HEAD (base)"]
  F --> T["Background thread in the copy, origin = background, linked to the main thread"]
  T --> R["Run starts in its own VM; tool answers 'started' at once; main agent carries on"]
  R --> W["Background agent works; its tool approvals go to the same person"]
  W --> E["Run reaches its final reply"]
  E --> G["vamd parks it on a review gate: summary, changed files, conflicts"]
  G --> C{"Person decides on the review card"}
  C -->|"Apply (APPROVED)"| AP{"Main Space free?"}
  AP -->|"no"| Q["Waits; applies when the live task ends"]
  Q --> AP
  AP -->|yes| M{"Conflicts now?"}
  M -->|none| OK["vamd writes the changed files into the main Space, records it in the main thread, drops the copy"]
  M -->|some| RF["Apply refused, card shows the files; person discards (or asks for changes, BG2)"]
  C -->|"Discard (REJECTED)"| D["Copy dropped, nothing changed"]
  C -->|"Ask for changes (BG2)"| CH["Fresh copy of the latest main files + its own changes, message delivered, same thread carries on"]
  CH --> W
  G -->|"7 days, no answer"| EX["Expired: copy dropped, notice"]
```

```mermaid
sequenceDiagram
  participant MA as Main agent (guest)
  participant V as vamd
  participant BG as Background run (own VM)
  participant App
  MA->>V: background_start {title, message, step: "2"}
  V-->>App: approval card "Start background job: Match invoices"
  App->>V: approve
  V->>V: copy Space (HEAD = main HEAD), thread, run, board step 2 -> in_progress
  V-->>MA: {status: started, backgroundId, threadId}
  V->>BG: start run with the message
  BG->>V: tool calls (approvals to the same person)
  BG->>V: final reply
  V->>V: diff copy vs base, main vs base -> changed files, conflicts
  V-->>App: review gate card + event background.review_ready, step 2 -> blocked "Review ready"
  App->>V: POST /v1/approvals/{id}/decide APPROVED
  V->>V: main Space free? apply files, snapshot, thread record
  V-->>App: event background.applied, step 2 -> completed
```

```mermaid
stateDiagram-v2
  [*] --> running
  running --> review: final reply
  running --> discarded: Stop on the background thread
  running --> failed: run failed
  review --> applying: Apply
  applying --> applied: files written
  applying --> review: conflicts found, Apply refused
  review --> discarded: Discard
  review --> running: Ask for changes (BG2)
  review --> expired: 7 days
  failed --> discarded: Discard or 7 days
  applied --> [*]
  discarded --> [*]
  expired --> [*]
```

How Apply decides, file by file (paths outside `.vam/`), comparing three file lists by content hash: **base** (main HEAD when the copy was made), **copy** (the copy's HEAD now), **main** (main HEAD now).

| Copy vs base | Main vs base | Result |
|---|---|---|
| same | any | keep main |
| changed, added or deleted | same | take the copy's version (or delete) |
| changed | changed to the same content | keep (no conflict) |
| changed | changed differently | **conflict**: Apply refused in BG1 |

## 3. Data

| Table / field | Type | Written by | Notes |
|---|---|---|---|
| `background_jobs` (new) | one row per job | vamd only | |
| · `job_id` | TEXT `bg_…` | vamd | Also the `backgroundId` the tool returns |
| · `owner_user_id`, `agent_urn` | TEXT | vamd | From the main run |
| · `main_space_id`, `main_thread_id`, `parent_run_id` | TEXT | vamd | Where it came from |
| · `copy_space_id`, `copy_thread_id`, `run_id` | TEXT | vamd | The hidden Space, its thread, the current background run |
| · `title` | TEXT ≤ 120 | from the tool | |
| · `base_manifest` | TEXT | vamd | Main HEAD at copy time (refreshed on Ask for changes) |
| · `state` | TEXT: `running`, `review`, `applying`, `applied`, `discarded`, `expired`, `failed` | vamd | |
| · `plan_step` | TEXT, nullable | from the tool | Task board link |
| · `changed_files`, `conflicts` | TEXT (JSON list of paths), at review | vamd | Capped at 200 paths each, with a count |
| · `review_approval_id` | TEXT | vamd | The review gate |
| · `created_at`, `review_at`, `decided_at` | INTEGER | vamd | `review_at` starts the 7 days |
| `spaces.hidden_for_job` (new column) | TEXT, nullable | vamd | Set on a copy Space; such Spaces are left out of every Space list and can't be named by other runs |
| `threads.origin_kind` | adds value `background` | vamd | Extends the primary agent's `origin`/`children` |
| `run_plans.link_kind` | adds value `background` | vamd | `link_id` = `job_id` |

The copy Space's files are a Drive9 HEAD pointing at the main Space's manifest; only changed chunks take new disk. Dropping a copy removes the hidden Space, its HEAD and snapshots, and leaves the chunks to the existing garbage collector. Erasing the main Space erases its copies.

## 4. Interfaces

**No new API routes.** The review card is an existing approval of kind `gate`, decided through the existing `POST /v1/approvals/{id}/decide`. The background thread is read through the existing thread routes, and Stop on it uses the existing stop route.

### New built-in tool: `background_start` (side effect: asks first)

- Input: `title` (required, ≤ 120 chars), `message` (required, ≤ 8 KiB, the brief: the background agent does not see the main conversation), `step` (optional, task board step id).
- Output on success: `{status: "started", backgroundId, threadId}`. The call returns at once; the result comes back on the review card, not as a tool result.
- Errors (typed tool errors): `background_limit` (2 open per Space or 4 per person), `background_not_here` (an App Space, or a run that is itself a background or delegated run). Unknown `step`: starts unlinked, with a note (as TB decided for hand-offs).
- The approval card says the title and the first 300 chars of the brief, and that the files land only after review.

### The review gate (kind `gate`, step id `background_review`)

- Card fields, all written by vamd from host facts: title, the background agent's final reply (as its own words, ≤ 4 KiB), changed files (path, added / changed / deleted, size), conflicts (paths), expiry time.
- Decisions: `APPROVED` = Apply. `REJECTED` = Discard. BG2 adds `SUBMITTED` with `{choice: "changes", message}` = Ask for changes. Only the job's owner may decide (the store's existing approver check; approver = owner).
- Apply answers at once; the apply itself runs when the main Space is free. If conflicts are found at apply time, the gate reopens with the new conflict list.

### Events (on the main thread's run outbox, so the stream and the board see them)

`vam.v1.background.started`, `vam.v1.background.review_ready`, `vam.v1.background.applied` (files count), `vam.v1.background.discarded`, `vam.v1.background.expired`. Payload: `jobId`, `title`, `threadId`, `state`, counts. No file contents.

### Task board

A step named by `background_start` gets `assignee = background` and link `background`. vamd moves it: started → `in_progress`; review ready → `blocked` with host line "Review ready"; applied → `completed`; discarded, expired or failed → `canceled`. No new board state.

## 5. Permissions and safety

- **Nothing lands without the person.** Only an `APPROVED` decision by the owner applies files. Agents cannot decide the gate (BG1 has no `background_apply` tool).
- **Same person, same agent, same rights.** The background run uses the main run's owner, agent, pinned agent version, model and policy. Its tool approvals go to the same person and the card names "Background: <title>".
- **Depth one.** A background run cannot call `background_start` or `delegate_run`; a delegated child cannot start a background job.
- **Memory:** the background run reads personal memory and the main Space's memory (the copy Space reads as its main Space); `remember` is refused, because no person is present (approved plan, memory table).
- **Not in shared Apps** in this lane (`background_not_here`); the App switch `background` comes later.
- **Limits:** 2 open jobs per main Space, 4 per person (open = running, review, applying, failed-not-dropped). Brief 8 KiB. 200 paths listed on a card. 7 days from review-ready to expiry.
- **Receipt:** the main run's receipt gets one line per job started (title, job id). The background run has its own receipt. Apply and Discard are recorded on the main thread as host records (who, when, files count).

## 6. Failure paths

| Case | What happens |
|---|---|
| vamd restarts or the VM crashes mid-job | The background run resumes from its last turn commit, like any run |
| Background run fails | Job `failed`; card says so, Discard only; dropped after 7 days |
| Person presses Stop on the background thread | Job `discarded`, copy dropped |
| Main Space busy at Apply | Job `applying`; applied by the same pass that starts queued work once the Space frees |
| Main files changed since the copy, same file | Conflict listed; Apply refused (BG1) |
| Crash during apply | Apply writes a new manifest first and moves HEAD last, so it either happened or not; the job stays `applying` and retries |
| Agent removed or access revoked | Running job stops, `discarded` with a notice; a job in review can still be discarded, Apply refused |
| Main Space erased | Its copies and jobs erased with it |
| Main thread ended | Nothing changes: the job carries on and the card waits |

## 7. What it changes in existing designs

| Item | Effect |
|---|---|
| Spaces, one live task per Space (decision 12, LW5) | **Builds on**: the copy is its own Space, so the rule holds |
| Turn commits, Stop, resume | **Builds on**: unchanged, per Space |
| Delegation (primary agent) | **Builds on**: same child-run start and depth-one rule; `origin_kind` gains `background` |
| Approvals and gates | **Extends**: a host-made gate on a run that reached its final reply |
| Task board (TB) | **Builds on**: uses the reserved `background` assignee; no new state (uses `blocked` + host line) |
| Background agents scope: "Apply is a normal turn, Stop can undo it" | **Deviates**, approved by Roshan 2026-12-10: Apply is a host step (no model, no tokens), recorded in the main thread; it is not undone by Stop. Undo apply is tracked for later |
| Background agents scope: tools `background_apply`, `background_discard` | **Deferred** (later, tracked): BG1 keeps Apply with the person only |
| Long work design | **Unchanged**: workers and background processes stay later |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| BG1 Start, review, apply | `background_start`, hidden copy Space, background thread, caps, review gate with changed files and conflicts, Apply (no conflicts, waits for a free Space), Discard, board link, events, 7-day expiry | M | Task board on main (or `feat/task-board`); runtime restores RR1 for parallel VMs |
| BG2 Ask for changes | `SUBMITTED {changes, message}`: fresh copy of latest main files with the job's own changes re-applied (its version wins, overlaps listed to the agent), message delivered, same thread continues | S–M | BG1 |
| BG3 App review card | Squrell-App: review card in the main thread (summary, files, conflicts, Apply / Ask for changes / Discard), "Background" badge in the children panel, board label | M | BG1 (BG2 for the third button) |

Later, tracked: `background_apply` / `background_discard` for the primary agent through its approval card; a cheaper model named by the agent's policy; App switch `background` for shared Apps; Undo apply (restore the HEAD before apply); keep-one-side conflict picker; line-level merge; notifications on review ready.

## 9. Questions

1. **For Roshan, by name (Your choice):** Apply as a host step instead of a model turn? The approved scope said "Apply is a normal turn, so Stop can undo it". A model turn costs tokens and needs a live VM just to copy files. **Recommended: host step**, recorded in the main thread, with "Undo apply" tracked for later.
2. Reuse the approvals queue (a gate) for the review card, so there are no new routes? **Recommended: yes.**
3. Conflicts in BG1: refuse Apply and list the files, fix them through Ask for changes in BG2? **Recommended: yes** (simplest first cut; no picker).
4. Board shows review as `blocked` with "Review ready" rather than a new `review` state? **Recommended: yes**, no change to approved TB requirements.
5. Background run uses the main run's model in BG1; policy-named cheaper model later? **Recommended: yes.**
6. Start needs the person's approval each time (asks first)? **Recommended: yes**, as the scope's flow shows; an App or agent switch can relax it later.

## 10. Please confirm

Approved by the coordinator on 2026-12-10 with questions 2 to 6 as recommended. Roshan chose the host step for question 1 on 2026-12-10.
