# Live answers in the chat: design

**Approved by Roshan, 24 December 2026, 11:13 AM IST, with the recommended answers.** Read against VAM main `51058d0` and Squrell App main `c374a85`. It covers all three parts of the [approved scope](https://claude.ai/artifact/M8vvJfv6g5UC2HDDgN2EDk). Nothing is built yet.

## 1. What it solves

Today the chat shows what the agent is doing, then the whole answer at once. With this design the answer grows on screen while the model writes it, on web and desktop.

## 2. How it works

VAM already receives the text in pieces. It now also keeps the reply being written in memory, and each open app gets the part it has not seen yet, up to four times a second.

```mermaid
flowchart TD
  A["Model sends a piece of text"] --> B{"Main answer of a chat run you started?"}
  B -->|"No"| X["Not shown live"]
  B -->|"Yes"| C["Mask secrets, hold back anything unclear"]
  C --> D["Live reply, kept in VAM's memory only"]
  D --> E["Your open live feed takes what is new, every 0.25 seconds"]
  E --> F["Web app reads the feed"]
  E --> G["Desktop app reads the feed"]
  F --> H["Chat draws the growing text"]
  G --> H
  H --> I["Saved answer replaces it when the run ends"]
```

**One question, step by step:**

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant VAM
  participant Model
  App->>VAM: Your message
  VAM->>Model: First request
  Model-->>VAM: "Let me check the file"
  VAM-->>App: reply.delta, first reply
  VAM-->>App: Step: reading notes.md
  Note over App: First reply becomes a small note
  VAM->>Model: Second request
  Model-->>VAM: Answer, piece by piece
  VAM-->>App: reply.delta, second reply, many times
  VAM-->>App: Run finished
  App->>VAM: Read the saved answer
  Note over App: Saved answer replaces the live text
```

**What happens to live text in the app:**

```mermaid
stateDiagram-v2
  [*] --> Growing: first piece arrives
  Growing --> SmallNote: the agent uses a tool
  Growing --> Dropped: the model starts the reply again
  Growing --> Saved: the run ends with an answer
  Growing --> Stopped: you press Stop
  SmallNote --> Saved: the run ends
  Saved --> [*]
  Dropped --> [*]
  Stopped --> [*]
```

"Dropped" is for the few cases where VAM asks the model to write a reply again, for example after a failed check. The new text then takes the place of the old.

## 3. Data

No new table, and nothing is written to disk.

| Where | What | Who writes it | How long |
|---|---|---|---|
| VAM memory | The current and the previous reply of each running chat run, already masked | VAM | Until the run ends |
| App memory | The live text of the open chat | App | Until the saved answer is loaded, or you leave the chat |

## 4. Interfaces

One new message on the existing `GET /v1/stream`. No new route, setting or agent tool.

```text
event: reply.delta
data: {"runId": "urn:vam:run:...",
       "payload": {"reply": 1766552400123, "at": 120, "text": "three invoices are"}}
```

| Field | Type | Meaning |
|---|---|---|
| `reply` | whole number | Which reply of the run this is. A different number means the model started a new one |
| `at` | whole number | Where the piece starts in that reply. `0` means from the beginning |
| `text` | text, up to 16 KB | The new words |

- It has no `id`, so catching up after a lost connection works as today.
- If you open or reopen a chat in the middle of an answer, the app gets that reply **from its beginning**. This is better than the scope promised.
- The stream's errors stay the same: 401, 403, and the limit of four open streams per person.
- **Desktop:** the part of the app that holds your sign-in opens the stream and passes the messages to the window. This was approved in the task board design. It adds two commands inside the app (start and stop), and nothing on the server.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Only your own chats | Same owner check as the feed today. Shared Apps are left out |
| Only runs you started | Helper agents, background jobs, schedules and reports are left out |
| No private reasoning | VAM already removes it before this point |
| No helper text | Summaries, advisor, judge and plan-step replies are left out |
| Secrets are masked | Text that could be the start of a secret waits until it is clear. This works when a secret is split over two pieces |
| Secrets can't be read | No live text for that run |
| Never saved | Not in the database, logs, receipts or usage |
| Limits | 256 KB per reply. After that the live text stops growing, and the saved answer follows |

The app draws live text with the same safe text view as saved answers.

## 6. Failure paths

| What happens | Result |
|---|---|
| The connection drops | The text stays, and the live line says "Reconnecting". The reply is then sent again from its beginning |
| The model fails halfway | The live text goes away and the error shows, as today |
| VAM restarts | The live text is lost. The chat follows the run as today |
| You press Stop | The text stays, marked "Stopped, not saved", until you leave the chat. See question 2 |
| The agent is revoked or the Space is deleted | The run ends and the live text goes away |
| Old app with new VAM, or new app with old VAM | The chat works as today |

## 7. Issues found while reading the code

| Problem | How the design handles it |
|---|---|
| **Some models write a tool call as plain text.** You would see raw code in the chat. | Only JSON that names one of the run's own tools is hidden. All other JSON is shown live. See "JSON in answers" below. |
| **VAM can mistake a JSON answer for a tool call today,** even without live text. | VAM checks the name against the run's tools first. See question 4. |
| **Some agents finish with a "task complete" tool,** and the answer is inside it. | Their final answer still appears at once. Text they write before it is live. See question 3. |
| **I found no masking on saved answers.** Live text is stricter, so a masked word could show in full once the answer is saved. | Not changed here. Noted as a separate follow-up. |
| **After a reload, "Let me check the file" looks like a full answer.** | It gets the same small note style there too. |

### JSON in answers

Today VAM reads any JSON object with a `name` or `tool` text, or a `cmd` list, as a tool call. So `{"name": "Asha", "age": 30}` counts as a call to a tool named "Asha", and the agent goes on working instead of giving that answer. This is from reading the code, not from a test.

```mermaid
flowchart TD
  A["JSON starts in the answer"] --> B{"Does it begin like a tool call?"}
  B -->|"No"| S["Show it live"]
  B -->|"Yes"| C["Wait for the name"]
  C --> D{"Is it one of this run's tools?"}
  D -->|"No"| S
  D -->|"Yes"| H["Hide it and treat it as a tool call"]
```

| The answer contains | Live text |
|---|---|
| `{"total": 42, "items": [...]}` | Shown as it is written |
| `{"name": "Asha", "age": 30}` | Waits for the name only, then shown |
| `{"tool": "read_file", "arguments": {...}}` | Hidden. It is a tool call, as today |

- "Begins like a tool call" means the first key is one that tool calls use, such as `name`, `tool`, `cmd` or `arguments`.
- If the name comes late in a real tool call, a little of it may show and then go away.
- **What still goes wrong:** if you ask for an example that names a real tool of that agent, VAM treats it as a call, as today. The agent's permissions still apply.

## 8. What it changes in existing designs

| Piece | Effect | Status |
|---|---|---|
| Live feed (task board, TB4) | Extends with `reply.delta` | Approved 24 December, with its three fields (question 1) |
| Desktop does not open the feed (TB5) | Extends: now it does | In the approved scope |
| Reading tool calls from plain text | Deviates: the name must be one of the run's tools | Approved 24 December, question 4 |
| Live line and steps | Builds on. The text sits above the line | No approval needed |
| Chat scrolling | Builds on. It follows growing text only when you are at the bottom | No approval needed |
| Checking for news every 2 to 3 seconds | No change, stays as the fallback | No approval needed |

## 9. Phases

1. **LS1, VAM sends live text** (VAM, M): the live reply, masking, who gets it, the new message, and the JSON check. Depends on nothing.
2. **LS2, web shows it** (Squrell App, M): growing text, small notes, Stop, and the swap to the saved answer. Needs LS1.
3. **LS3, desktop shows it** (Squrell App, M): desktop opens the feed. Needs LS2. Its live steps also arrive faster.

Release order: VAM, then the server update, then the app.

## 10. Questions, all answered yes

1. **Is `reply.delta` with the three fields `reply`, `at` and `text` right?** Recommended: yes. The scope named the run, a position and the text. `reply` is the extra one, and it lets the app tell a new reply from more of the same.
2. **Keep the half-written text after Stop?** Recommended: yes, marked "Stopped, not saved". VAM does not save it, so it is gone when you come back. The other way is to remove it at once.
3. **May agents that finish with the "task complete" tool stay without a live final answer for now?** Recommended: yes. Supporting them means reading a tool call while it is still being written, which is a bigger change.
4. **May VAM treat JSON as a tool call only when it names one of the run's tools?** Recommended: yes, as part of LS1. It changes how agents work, not only what you see. Without it, JSON answers can still be mistaken for tool calls, live or not.

## 11. Status

Scope and design approved. Next: the spec for LS1.
