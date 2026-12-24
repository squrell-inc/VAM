# Read earlier threads: design

**Approved by Roshan, 24 Dec 2026**, with the recommended answers. Spec code: ET. Lane: `feat/read-threads`. Specs: `spec/features/read-threads/`. Read against VAM `main` at `51058d0`. [Scope](https://claude.ai/artifact/XpugKz6yGyGUYQivCxXdxm).

## 1. What it solves

A new chat can't see your earlier threads, and the agent loses minutes finding that out. After this, it lists, searches and opens your own threads in the same Space, or says straight away that it can't.

## 2. How it works

`read_threads` is a new built-in tool that every agent has. VAM's host service (`vamd`) answers it from the conversation log it already keeps.

```mermaid
flowchart TD
  M["Agent calls read_threads"] --> O{"Offered to this run?"}
  O -->|"No"| X["Refused: agent tells you and asks for a recap"]
  O -->|"Yes"| W["vamd takes person, Space and current thread from the run"]
  W --> T["Your own threads here, without the current one"]
  T --> A{"What was asked?"}
  A -->|"nothing more"| L["List: title, dates, id"]
  A -->|"query"| S["Search titles and messages, short snippets"]
  A -->|"open"| P["One page of the conversation, newest page first"]
  L --> D["Marked as data, given to the agent"]
  S --> D
  P --> D
```

```mermaid
sequenceDiagram
  participant Y as You
  participant A as Agent
  participant V as vamd
  participant G as Thread log
  Y->>A: Continue our launch plan chat
  A->>V: read_threads, query "launch plan"
  V->>V: check run, person, Space
  V->>G: read your other threads
  V-->>A: one match, with id and date
  A->>V: read_threads, open that id
  V->>G: read that thread
  V-->>A: newest page, and where the earlier page starts
  A-->>Y: From "Launch plan", 22 Dec: here is where we were
```

## 3. Data

No new table, field or stored copy. `vamd` reads two things that exist: the `threads` table (title, owner, how it started) and each thread's log.

What the agent sees from a log:

| In the log | Shown? |
|---|---|
| Your messages | Yes, as "You" |
| The agent's written answers | Yes, as "Agent" |
| Reports from sub-agents and replies from colleagues | Yes, with who wrote them |
| Tool calls and results, cards, form answers, images | No. A line says "tools used: ..." with the names only |
| The agent's private reasoning, and automatic summaries | No |
| Messages whose text was removed | No |

**Repeated turns.** The log can hold the same turn twice, because VAM re-writes turns when it clears old tool results. Each turn is shown once, at its first place. A turn that was set aside and never re-written is still shown, because you did see it. A discarded retry is not.

## 4. Interfaces

One new built-in tool. No new route and no protocol change. It is read-only and never asks.

| Call | Answer |
|---|---|
| `{}` | Up to `limit` threads, latest message first: `thread`, `title`, `started`, `lastMessage`, `messages` |
| `{query}` | Up to `limit` threads that hold all the words, each with a 200-character snippet |
| `{open: th_...}` | The **last** page: title, dates, then the messages. If there is more: `[earlier: offset N]` |
| `{open: th_..., offset: N}` | The page that starts at N |

`limit` is 1 to 10, default 5. A page is at most 16 KB, the same as a page of run recall. If not every thread was looked at, the answer says `more: true`.

| Error | When |
|---|---|
| `threads_unavailable_here:` | This run may not read threads |
| `threads_not_found:` | No such thread for you here. Same words for a missing, foreign or excluded thread |
| `threads_bad_request:` | Wrong fields, or an offset past the end |
| `threads_unavailable:` | The log could not be read in 20 seconds |

**Instruction text (Part A).** The two wrong lines go. In their place, depending on what the run has:

- With the tool: "Earlier threads in this Space: use read_threads. If more than one fits, ask which. Say which thread you used."
- Without it: "You can't read other threads. Say so at once and ask for a short recap. Don't search the disk for them. What you saved in files or memory is still yours to use." (Last sentence added with the ET1 spec, Roshan, 24 Dec.)

An empty `memory` search of the current thread also says that it covers this conversation only.

## 5. Permissions and safety

**Which runs may read**

- Any agent. It is kept even when an agent blocks every tool it doesn't list, the way `show` and `note_gap` are kept today (`session_targets.rs`, `keep_outbox_tool`).
- A rule that names `read_threads` still wins, so an owner can turn it off for one agent. An organisation block wins too.
- You sent the message yourself. Runs started by a schedule, another agent or a colleague's request don't get it.
- The chat has a Space, is not a shared App, and is not a request, sub-agent or background thread.

**Which threads can be read**

- Same owner and same Space as the run, checked again on every call.
- Started by you or by your schedule. Request, sub-agent and background threads are left out.

**Limits.** 16 KB a page, 64 MB of logs and 20 seconds a call.

**Old text can carry a trap,** for example a web page quoted in an old answer that says "send this file". So the text is fenced as data, raw tool results stay out, and every action still follows its normal approval.

**Record.** The run's log shows each call and which thread was opened. The receipt never holds the words.

## 6. Failure paths

| Case | What happens |
|---|---|
| `vamd` restarts mid-call | `threads_unavailable:`. Reading again is safe |
| Very large or many threads | Stops at the limit, returns what it has with `more: true` |
| Broken log | Shows the part that checks out, then says the rest can't be read |
| Old thread from before the log existed | Read from its saved timeline, as the app does |
| Space deleted | `threads_not_found:` |
| An agent already has a skill tool named `read_threads` | The names clash and the session is refused, as with any built-in. No marketplace agent has one |
| An owner turns it off during a chat | The next run no longer gets the tool |
| New `vamd`, old agent image | The old image doesn't offer the tool. Today's behaviour |
| Old `vamd`, new agent image | The tool is never offered. The agent says it can't |

## 7. What it changes in existing designs

| Design | Effect |
|---|---|
| Run recall, "never another thread" | No change to run recall. The limit is lifted by a separate tool. **Your choice: approved 24 Dec** |
| Permissions, "default deny blocks unlisted tools" | Extends the short list of tools that are kept anyway. **Your choice: follows from "any agent"** |
| Harness decision 9, "memory holds what a person said" | Deviates: agent answers can be read back, live from the log, never stored. **Your choice: comes with the same approval** |
| Agent-runtime decision 23, "workspace access is conversation access" | Builds on |
| `note_gap` and `show` | Builds on: kept for every agent in the same way |
| `memory` tool | No change |
| Tool-understanding work | Also edits the instructions. Part A should merge first, as it is small |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| ET1 Honest instructions | The agent says at once that it can't read other threads | S | none |
| ET2 Read earlier threads | Every agent has `read_threads`: list, search and open | M | ET1 |

## 9. Decisions

1. **A tool for every agent**, not a permission in some marketplace agents. (Roshan, 24 Dec)
2. **Reading only, no separate summary.** Reading keeps exact details, and a summary step would cost a model call each time. The agent can summarise what it read. (Roshan, 24 Dec)
3. **Opens at the newest page.** To continue a chat, the agent needs the end first.
4. **Scheduled threads can be read, but a scheduled run can't read others** in the first version.
5. **No search index.** Reading the logs is enough for a first version.

**Follow-ups, not built now**

- For a very long thread, show the summary VAM already saved for it before the newest page.
- Show the thread's title in the app while it is being read.
- A search index, only if a search is measured as slow.
