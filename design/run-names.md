# Keep the original run name in history: design

Status: APPROVED by Roshan, 24 Dec 2026, with both answers in section 10. Lane `fix/run-names`. The app fix `fix/chat-order` it waited for reached Squrell App `main` on 24 Dec, so the spec can start. Background: [brainstorm, approach B](https://claude.ai/artifact/RAKtQ3oyPbgzzNGMDX2qMV). Read against VAM `main` at `51058d0`. No code on this page.

## 1. What it solves

When a long run shortens old tool results, VAM saves the turns after them again and labels them all with the **newest** run. After this change, each saved-again turn also says which run it first came from, so the app and VAM can stop guessing.

## 2. How it works

```mermaid
flowchart TD
  A["Run 16 shortens an old tool result"] --> B["VAM hides the old copies and saves the turns again (as today)"]
  B --> C{"Same turn as the old one in this place?"}
  C -->|"Yes"| D["Label: saved by run 16, first came from run 5 (new)"]
  C -->|"No, it is new"| E["Label: run 16 only"]
  D --> F["The next time it is saved again, it still says run 5"]
```

VAM walks the old and new lists side by side, the same rule the app fix uses:

- Two turns are the same when their content is identical, or when they carry the same tool call id. A shortened tool result keeps its call id.
- Matching stops at the first difference. Everything after that is new.
- A copy of a copy keeps the very first origin.

```mermaid
sequenceDiagram
  participant G as Agent in the VM
  participant V as VAM recorder
  participant L as Saved log
  participant P as Squrell App
  G->>V: next model request, old result shortened
  V->>V: compare with what the log holds
  V->>L: hide the old copies (as today)
  V->>L: save again, with origin (new)
  P->>L: read the thread
  L-->>P: turns, each copy with its origin (new)
  P->>P: show each turn under its own run
```

The agent sees no difference. Nothing it reads or is sent changes.

## 3. Data

One new optional field on a saved message, written only by VAM and only on saved-again turns:

| Field | Type | Meaning |
|---|---|---|
| `origin.run` | text | The run the turn first came from |
| `origin.ts` | time | When it was first saved |
| `origin.seq` | number | Its first place in the log |

- The existing `run` field keeps its meaning: the run that wrote this line.
- The field is part of the log's tamper check, like the other labels.
- The log version stays 1. Older VAM versions already skip fields they don't know, and their tamper check still passes.
- No new table. About 150 bytes for each saved-again turn.

## 4. Interfaces

| Route | Change |
|---|---|
| `GET /v1/workspaces/{id}/threads/{thread}/messages` (`view=all`) | Each saved-again record also carries `origin` with the three values above. **New field in the answer, approved** |

No new route, tool or error. Older apps ignore the field.

## 5. Issues found in VAM, and the fix

VAM itself also reads the log by run name, so today's wrong label misleads it too. I found these by reading the code. I have not seen them happen on a real thread.

| Today, after turns are saved again | After this change |
|---|---|
| The newest run's receipt can count memory lookups and saves made by earlier runs | Each counts for its own run only |
| A message you send while the agent works can be marked delivered without reaching it, if an older message had the same words | Old copies are not counted as delivered |
| After a crash, the run can think it has used more steps than it has, and stop early | Copies are not counted as steps |
| Loop warnings can be counted twice in the agent's gap notes | Counted once |
| A copied message from another agent or a colleague can show as "You", and lose its tagged people | Sender and tags are taken from the first copy |

Two rules cover all of them:

- **Reading the whole log:** skip turns that have an `origin`, because the first copy is there too.
- **Reading only what is visible:** use `origin.run` when it is there.

## 6. Permissions and safety

- Only VAM writes `origin`. The agent and the app can't set it.
- It names runs of the same thread only, which the reader can already see.
- Who can read a thread does not change.

## 7. Failure paths

| If | Then |
|---|---|
| A saved-again turn can't be matched | No `origin`. It is labelled as today and nothing is dropped |
| VAM restarts mid-run | Origins are read back from the log |
| A node is moved back to an older VAM | The log still opens. New copies have no `origin` until it is upgraded again |
| The thread was already jumbled before this change | Its old labels stay, because the log is never rewritten. The app fix repairs how it looks |
| Such a thread is saved again later | `origin` points to the already mislabelled copy. The app follows that copy to its real original, with the matching it already has |

## 8. What it changes in existing designs

| Existing | Effect |
|---|---|
| Saved log format, version 1 | Extends, with one optional field. **Approved** |
| "Hide and save again" when history changes | Builds on. Nothing is ever deleted |
| Thread messages route | Extends, one field. **Approved** |
| App fix `fix/chat-order` | Builds on. Its matching stays for older threads |
| "Carry on without the past" when it can't be loaded | Changes: the run stops and asks to retry. **Approved** |

## 9. Phases

1. **RN1, keep the origin (VAM):** the field, the route, and the five fixes in section 5. Size S. Nothing blocks it.
2. **RN2, use it in the app (Squrell App):** show the original run and time from `origin` first. Size S. Needs RN1.
3. **RN3, when the past can't be loaded (VAM):** stop the run before it starts, say so, and hide nothing. Size S. Independent.

Lane `fix/run-names` in both repos. RN1 needs a node rollout.

## 10. Questions, answered

1. **Show `origin` in the thread messages route too?** Yes (Roshan, 24 Dec). The app can only use it if the route returns it.
2. **What happens when VAM can't load a thread's past?** Stop and ask to retry (Roshan, 24 Dec). This is a rare case, for example when the disk is full. Today the run carries on without it and nobody is told. Now: **the run stops before it starts**, and says "Could not load this conversation. Nothing was lost, please try again."

Why: when a run carries on without the past, VAM hides the whole earlier conversation from the agent, so **every later run forgets it too**. Stopping keeps it safe.

```mermaid
flowchart LR
  A["Past can't be loaded"] --> B["Today: carry on"]
  B --> C["Earlier turns hidden from the agent for good"]
  A --> D["New: stop and say so"]
  D --> E["Try again, with the full past"]
```

## 11. Outcomes

- Every newly saved-again turn keeps its first run and time.
- Receipts, step counts and delivered messages are right after a long run.
- The app no longer has to guess for new threads.
- A run never carries on silently without the thread's past.

Not included: rewriting old logs, or changing when tool results are shortened.

## 12. Next

The spec for RN1.

## Appendix: code the RN1 and RN3 specs start from

Read at `51058d0`.

| Piece | Where | Reads the log as |
|---|---|---|
| Hide and save again | `crates/vam-orchestrator/src/thread_recorder.rs`, the request path (`prefix_mismatch` and the rebase branch) | writer |
| Record header | `crates/vam-storage/src/thread_log.rs`, `Record`, `NewRecord`, `build_line`, `parse_line` | both |
| Receipt memory facts | `memory_tool.rs`, `memory_facts` | visible only |
| Steers already delivered | `inbox.rs`, `logged_user_messages_in` | whole log |
| Steps used, after a crash | `resume.rs`, `log_facts` | whole log |
| Loop warnings | `gap_notes.rs`, `count_loop_warnings` | whole log |
| Sender and tags | `api/threads.rs`, `mentions_by_seq`; `delegation/report.rs`, `agent_authors` | whole log, by page |
| Past can't be loaded | `api/mod.rs`, `apply_thread_start` and `attach_log_resume_context` | n/a |
