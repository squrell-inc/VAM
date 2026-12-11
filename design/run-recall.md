# Run recall: design

Status: **shipped 2026-12-10** (RC1). Approved by the coordinator 2026-12-10 under Roshan's harness drive (questions 2 to 5 as recommended; question 1: Roshan picked the whole thread, 2026-12-10). Design page: https://claude.ai/artifact/Np6carcMuUz2bkNbX5rWeX.
Scope: https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw (lane 4, choice N2). Plan: https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q. Spec code: RC, specs at `spec/features/run-recall/`.

## 1. What it solves

When a tool result is cleared from view, the agent can open it again with `memory {kind: run}`, but only until a compaction, a park, a crash or a new task. After that it answers `memory_not_found:` (`vam-runtime/src/memory.rs:439-445`, MC-R11, decision D5), so the agent re-runs slow or costly tools. The host thread log already keeps every original result, before each clearing `rollback` (`vam-storage/src/thread_log.rs`). Run recall lets vamd answer the run kind from that log when the VM has no copy.

## 2. How it works

The rule stays: memory is a tool the model asks; nothing is pushed. Run recall returns only tool results (host truth about work). It never returns what a person said, and nothing goes to the `vam.memory` broker (rule 2b, harness decision 9).

```mermaid
flowchart TD
  M["Model calls memory kind run"] --> Q{"open or query?"}
  Q -->|"open call id"| C{"Copy in the VM?"}
  C -->|"yes"| A1["Page from the VM copy (today)"]
  C -->|"no"| H["Host call to vamd: memory kind run"]
  Q -->|"query"| L["Search VM copies (today)"]
  L --> F{"Fewer hits than limit?"}
  F -->|"no"| A2["Answer"]
  F -->|"yes"| H
  H --> T["vamd finds the run's thread from the lease, never from the model"]
  T --> R["Read this thread's log, main lane, all records incl. rolled-back ones"]
  R --> O["Keep original tool results only: skip placeholders, redacted bodies, image bytes"]
  O --> K{"open or query?"}
  K -->|"open"| P["Newest original for that call id, 16 KB page"]
  K -->|"query"| S["Keyword score, newest first on ties, up to limit, 200-char snippets"]
  P --> FE["Fenced as data, at most 16 KB"]
  S --> FE
  FE --> G["Guest merges with VM hits, drops repeats by call id"]
  G --> A2
```

```mermaid
sequenceDiagram
  participant M as Model
  participant RT as Runtime (VM)
  participant V as vamd
  participant LG as Thread log
  Note over RT: after a park the VM copies are empty
  M->>RT: memory {kind: run, open: call-7}
  RT->>RT: no copy for call-7
  RT->>V: host call memory {kind: run, open: call-7, offset: 0}
  V->>V: run id from lease, thread from run (live session tree first, then committed head)
  V->>LG: read records (main lane)
  LG-->>V: records
  V->>V: newest ToolResult for call-7 that is not a placeholder
  V-->>RT: fenced page, [more: offset N] if longer
  RT-->>M: result
```

Life of one tool result, after this lane (dashed lines are new):

```mermaid
stateDiagram-v2
  [*] --> InView: tool returns (original written to the log)
  InView --> Cleared: clearing pass (copy kept in the VM)
  Cleared --> InView: memory open (VM copy)
  Cleared --> Gone_from_VM: compaction, park, crash, new task
  InView --> Gone_from_VM: compaction
  Gone_from_VM --> InView: memory open or query (vamd reads the log)
  Gone_from_VM --> Removed: redact or Space erase
  Removed --> [*]: memory_not_found
```

## 3. Data

| What | Type | Who writes it | Change |
|---|---|---|---|
| New tables | none | n/a | First cut scans the log; no index, no new store of text |
| Thread log | existing records | vamd recorder | Read only. Originals are already kept before each clearing `rollback` |
| VM copies | in-VM map | runtime | No change; still checked first |
| Harness lever `context.recall_from_log` | bool, default true | harness profile | New lever, so a benchmark can turn host recall off |
| Receipt `memory.reads.run` | count | vamd, from the log | No change: host-answered run calls count as run reads, refusals do not |

## 4. Interfaces

No new API route, no proto change, no new tool. The guest already forwards `agents`, `personal` and `space` as a host call of the `memory` tool; vamd now also accepts `kind: run` on that same call.

**`memory` host call, `kind: run`** (read-only, never asks)

| Field | In | Meaning |
|---|---|---|
| `kind` | `"run"` | as today |
| `open` | call id | one of `open` or `query`, as today |
| `offset` | bytes, only with `open` | page start, as today |
| `query` | text, at most 500 chars | as today |
| `limit` | 1 to 10, default 5, only with `query` | as today |

Answers, same shapes the VM gives today:
- `open`: the result text, at most 16 KB, plus `[more: offset N]`. A result that had images says `[image left out]` in its place.
- `query`: up to `limit` lines `call id · tool · snippet`.
- `memory_not_found:` no original for that call id in this conversation (never run, redacted, or erased).
- `memory_unavailable:` the log could not be read in 20 s, or old vamd. The model is told to re-run the tool.
- `memory_bad_request:` same checks as today.

Text the model sees (map line and tool description) changes from "tool results of this task that were cleared from view" to "tool results of this conversation that were cleared from view, also from before a summary or a restart".

## 5. Permissions and safety

- Same tool, same Cedar decision (`builtin:memory`); nothing new to allow.
- vamd takes the thread from the run's lease. The model cannot name a thread, Space or run. Never another thread, never a child lane.
- Only `ToolResult` parts are returned. Person turns, steers, assistant text and reasoning are never returned.
- Redacted bodies and erased Spaces answer `memory_not_found:`.
- Answers are fenced as data, like the other host kinds.
- Limits: 16 KB per answer; scan at most the newest 64 MB of the thread's log (older records answer `memory_not_found:`); 20 s.
- Receipt: the run count only, never a query or text (MC-R13 unchanged).

## 6. Failure paths

| Case | What happens |
|---|---|
| vamd crash or restart mid-call | Guest gets a host-call error, answers `memory_unavailable:`; the call is read-only, so a retry is safe |
| Slow or large log | 20 s limit, then `memory_unavailable:`; scan capped at 64 MB |
| Session tree gone (run ended) | Read the committed head, as receipts do today |
| Revoked agent, ended run | No lease, no answer; the run is already over |
| Deleted Space | Log gone, `memory_not_found:` |
| Torn last log line | Reader skips it (existing behaviour) |
| New guest, old vamd | Old host answers `memory_unavailable:`; guest shows the run text that says to re-run the tool. Roll out vamd first |
| New vamd, old guest | Guest never forwards; today's behaviour |

## 7. What it changes in existing designs

| Existing piece | Effect | Note |
|---|---|---|
| Memory decision D5, "run kind opens only results cleared since the last compaction" (`design/memory.md`) | Deviates, approved | Roshan approved N2 on 2026-12-09: the run kind reads the host log after a compaction, park or crash |
| MC-R11 (copies gone after resume, answer not found) | Deviates, approved under N2 | The VM part stays; vamd now answers from the log |
| Earlier tasks in the same thread | Extends N2, Roshan's choice | Roshan picked yes on 2026-12-10: earlier tasks of the same thread are included |
| Ledger and memory rule (harness decision 9) | Builds on | Host truth about work, read only when the model asks |
| Lane 1 static and per-run system blocks | Builds on | The map line is static text; one cache change at rollout |
| Lane 5 memory switch (N1, shipped) | Builds on | Lane 5 keeps the `memory` run kind for every run, also with `memory: off` (`design/app-switches.md:79`), so recall works there too: it is host truth about this conversation, not memory |
| Approved plan: "ranked with FTS5" | Simplified | First cut scans; FTS5 becomes RC2, only if measured slow, since an index is a new store of text that erase must reach |
| Memory design "later" list item "opening results from before a compaction, an earlier task or a resume" | Done by this lane | |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| RC1 Recall from the log | vamd answers `memory kind run` from the thread log when the VM has no copy (open and query top-up); text, D5 and MC-R11 updated; lever `context.recall_from_log` | S | none (lane 3's steer ingest is independent) |
| RC2 FTS5 ranking | Per-workspace FTS5 index of tool results with bm25 ranking, erased with the Space and on redact. Only if RC1 measures a scan over 1 s on a 64 MB thread | S | RC1, memory M12 erase hook |

## 9. Questions

1. **Answered by Roshan, 2026-12-10: yes.** Include earlier tasks of the same thread, not only the current task after a compaction, park or crash? Recommended: yes. It is the same conversation the agent already sees, it is the case people hit most ("use the numbers you pulled yesterday"), and it costs nothing extra.
2. Does RC1 need a paid benchmark row before it is on by default (harness decision 3)? Recommended: no. It only changes answers that fail today, and the lever lets a benchmark turn it off. Unit and e2e scenarios prove it.
3. Scan cap of 64 MB per thread? Recommended: yes; most threads are far smaller, and RC2 lifts it if needed.
4. Return a result that is still in view (a duplicate)? Recommended: yes in RC1; snippets are short, and filtering needs a second pass over the live context.
5. Build RC2 now? Recommended: no, only if RC1's measurement asks for it.

## 10. Please confirm

Approve this design, with question 1 answered by Roshan, so the RC1 spec can be written.
