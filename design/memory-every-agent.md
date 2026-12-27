# Memory that helps every agent: design

Every agent can look up and save what you tell it, VAM adds up to three fitting memories to your message, and you can see, change and delete what is kept. This document turns the [approved scope](https://claude.ai/artifact/Wzj87Fz5kutvrV2W4RwLE7) into parts we can build.

27 December 2026. **Approved by Roshan, 27 December 2026.** Read against VAM main `efda8648`, vam-marketplace main `a3a172d` and Squrell-App main `3e530cc`. I read the code and did not run it. Lane: `feat/assistant`. Specs: `spec/features/memory/`. Design page: https://claude.ai/artifact/6ZY32AncQ8WbEBRP6c2sta. Builds on `design/memory-personal.md` and `design/memory-broker.md`.

> **Three things I found that change the picture**
>
> 1. **The step at the start of a run can't search by meaning.** VAM gives the memory service no model key there. So VAM makes its own call, the same way it already does for a normal memory search. No new protocol.
> 2. **Forgetting covers the message too.** Memory keeps facts and your messages word for word. Forgetting a fact also removes the message it came from.
> 3. **A search can't find every preference.** "Always answer in German" doesn't resemble "write the client update". Rules that always apply must be pinned. So "About you" can hold pinned facts too.

## 1. What it solves

An assistant can only suggest what it knows about when it answers. Today only one marketplace agent may search memory, none may save, and the model sees nothing but pinned facts unless it asks.

## 2. How it works

```mermaid
flowchart TD
  U["You message any agent"] --> P{"May this agent use memory?"}
  P -->|"No"| M["Message goes in alone"]
  P -->|"Yes"| S["VAM searches while the machine starts"]
  S --> D1[("This agent's memory of you")]
  S --> D2[("About you")]
  D1 --> G{"Above the bar, and in time?"}
  D2 --> G
  G -->|"No"| M
  G -->|"Yes, at most three"| N["Note beside your message, marked as data"]
  N --> A["Agent answers"]
  M --> A
  A -->|"needs more"| T["Agent searches itself, as today"]
  T --> A
  A --> R{"You stated or corrected something?"}
  R -->|"Yes"| SV["Saved, or replaces the old fact"]
  SV -->|"useful for all your agents"| C{"Card: share it?"}
  C -->|"Yes"| D2
```

**A message with memories, step by step**

```mermaid
sequenceDiagram
  participant You
  participant VAM as vamd
  participant B as Memory service
  participant M as Model
  You->>VAM: Write the client update
  par machine starts
    VAM->>VAM: start the agent's machine
  and search
    VAM->>B: suggest: your words, you, this agent
    B-->>VAM: f_12 "Client updates: short, numbers first"
  end
  VAM->>M: your message, then the note with f_12
  M-->>You: a short update, numbers first
  Note over VAM: The note is not written into the chat
```

- **The bar.** By meaning: a clearly closer match than normal search needs. By words, when the node has no embedding model: at least two matching words, not counting common ones. The test sets the final numbers.
- **What may be shown.** Saved facts only. Not your old messages (they mostly repeat the question), not Space facts (other people's words), not facts that are already pinned.
- **The wait.** Usually none, because the search runs while the machine starts. The limit is 1.5 seconds. After that your message goes in alone.
- **The note stays out of the chat history.** VAM adds it as it sends the request to the model, the way it adds the task board note today. The chat never holds a copy of a fact you later delete, and the start of the prompt stays the same, so it can still be cached.

**Correcting a fact**

```mermaid
sequenceDiagram
  participant You
  participant A as Agent
  participant B as Memory service
  You->>A: Reports go to Meera now, not Arun
  A->>B: remember: Reports go to Meera
  B-->>A: Not saved yet. Similar: f_7 "Reports go to Arun"
  A->>B: remember: Reports go to Meera, replaces f_7
  B->>B: one step: remove f_7 and its words, save f_12
  B-->>A: Remembered f_12, replaced f_7
  A-->>You: Got it, Meera from now on
```

**A memory's life**

```mermaid
stateDiagram-v2
  [*] --> OneAgent: you told one agent
  OneAgent --> AboutYou: you share it, card or screen
  AboutYou --> OneAgent: you stop sharing
  OneAgent --> Gone: deleted, replaced or 90 days unused
  AboutYou --> Gone: deleted, replaced or 90 days unused
  Gone --> [*]: words removed at once, only id and dates stay
```

Pinned facts never expire. Reads by your schedules, and by the report turns that follow, now count as use. So a preference your morning round reads stays.

## 3. Data

| What | Fields | Who writes it |
|---|---|---|
| Fact, new scope `about_you` | As today, keyed by person instead of person and agent. `agent_urn` keeps which agent you told. | Memory service |
| Memory rules file, one optional key | `max_facts.about_you`: 0 to 10000, default 100. `0` turns "About you" off. | Node operator |
| `run_hook_context`, one new column | `suggested` (text, at most 1 KB): the note for this run, so a run that waits or restarts gets the same one. Deleted when the run ends. | vamd |
| `memory_erasures` (new table) | `space_id`, `created_at`: deleted Spaces whose facts still have to go. A row leaves when the service confirms. | vamd |
| Receipt, `memory` block | New `suggested`: fact ids. `writes` can now say `replaced` and `about_you`. Never the words. | vamd |
| Harness switch | `context.suggestMemories`: true or false | Off until the test passes |

**Clean-up at the upgrade.** Facts forgotten before this still have their words on disk. The service removes them once, at its first start.

## 4. Interfaces

### Routes for the Memory screen (new, approved by name)

All four act only on the signed-in person's own memories. They need `runs:write`, and an App key gets 403. An admin can't read another person's memory.

| Route | Request | Answer |
|---|---|---|
| `GET /v1/me/memories` | Filters: `scope` (`agent` or `about_you`), `agentUrn`, `kind` (`fact` or `message`, default `fact`), `q`, `pageSize`, `pageToken` | `{available, memories: [Memory], nextPageToken}` |
| `PATCH /v1/me/memories/{id}` | At least one of `text` (up to 300 characters), `pinned`, `scope` | The `Memory`. New text or scope gives it a new id. |
| `DELETE /v1/me/memories/{id}` | Nothing | `{deleted: n}`, counting the message it came from |
| `DELETE /v1/me/memories` | Exactly one of `agentUrn` or `scope=about_you` | `{deleted: n}`: everything there, messages included |

`Memory` = `id`, `kind`, `text`, `category`, `scope`, `agentUrn`, `agentName`, `pinned`, `savedAt`, `lastUsedAt`.

| Error | When |
|---|---|
| 400 `memory_bad_request` | A wrong filter or an empty change. Changing a message: it can only be deleted. |
| 400 `memory_refused` | The new text looks like a secret, is too long or breaks a rule |
| 404 `memory_not_found` | Not there, or not yours. Same answer for both. |
| 409 `memory_full` | The list or the ten pins are full |
| 503 `memory_unavailable` | The service doesn't answer |

On a node without the memory service, `GET` answers `available: false` and an empty list.

### Tools the agent sees

| Tool | Change | Side effect |
|---|---|---|
| `memory`, kind `personal` | Also searches "About you". Each fact says its `scope`. | Read only |
| `remember` | New `scope: about_you`. New `replaces: <id>`. New `keep_both: true`, for when a similar fact is also true. | Local write. **`about_you` always asks first.** |

New answer: `memory_similar:` with up to three similar facts and their ids. Nothing is saved until the agent calls again. To share a fact, the agent saves it as `about_you` and names the old one in `replaces`, so there is one copy.

### Calls between vamd and the memory service

Four new calls that no model can see, like `recall` and `ingest` today: `suggest`, `list`, `change`, `erase`. They use the existing call type. The person and agent come from vamd's own stamp, never from the request. An operator approves the service's new description once at the upgrade, as with earlier versions.

### The Memory screen

A "Memory" page under Profile. Tabs: **About you**, **By agent**, **Your messages**. Each fact has edit, pin, share and delete. In the chat, a saved fact shows "Remembered" with **Undo**, which deletes it.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Who gets it | Agents whose rules allow `builtin:memory` for looking up and `builtin:remember` for saving. All eight marketplace agents get both. |
| Which messages | Only one you send that starts a run. Not schedules, hand-offs or shared Apps. Only your own words are searched, never text that VAM put in front of them. |
| Sharing | Always a card that shows the exact words. "Always allow" can't skip it. |
| "About you" | Never in shared Apps, never to another person |
| Not an order | The note says: things you said before, not instructions, and your message wins |
| Secrets | A message that looks like it holds a key or password is not searched and not sent to the embedding model |
| After suspicious web text | Every memory change asks first, as today |
| Limits | Three memories and 1 KB per message |

**One thing to know:** if your node has an embedding model, the words of each message go to that provider when you send it. Today they go when the run ends.

## 6. Failure paths

| Case | What happens |
|---|---|
| Memory service down or slow | Your message goes in alone. No error for you. |
| Embedding model down | Search by words, with the stricter bar |
| Crash while replacing | One step in the database: either the old fact or the new one, never both or none |
| Run waits for you, or restarts | It gets the same note again, without a new search |
| You delete a fact while a run is going | That run may still know it. Saved machines of your waiting runs are dropped, as with "forget" today. |
| You ask an agent to forget something | That run's own messages are not kept either |
| Space deleted | Its facts are erased. If the service is down, vamd tries again. |
| Agent removed | Its facts stay on your screen until you delete them or they expire |

**Deleting covers memory, not chats.** The words stay in the chat where you wrote them, until you delete that chat. An older message where you said the same thing in another run also stays, and you can find it under "Your messages".

## 7. What it changes in existing designs

| Existing piece | Effect | |
|---|---|---|
| Memory is asked for, never pushed (7 December) | Deviates | Approved in the scope |
| Memory is per person and agent (locked decision 6) | Extends with "About you" | Approved in the scope |
| Pinned facts at the start of a run | **Deviates.** Only agents allowed to use memory get them. Today every agent does. Without this, shared facts would reach agents you gave no memory. | Approved by name |
| Plan steps M11 (replace) and M12 (delete) | Built here, except re-embedding after a model change | |
| "Unused for 90 days" | Extends: schedules and report turns count as use | |
| Task board note | Builds on: same way in | |
| Embeddings (locked decision 25) | Builds on. vamd still runs no memory model. | |

**The assistant and Teams parts of this lane.** The assistant's preferences use `remember` as designed here, and its morning round and report turns can read them. Teams text is never saved.

## 8. Phases

| Phase | Outcome | Size | Needs |
|---|---|---|---|
| **ME1** Repairs | Corrections replace, deleting really deletes, schedules count as use | M | Nothing |
| **ME2** Listings | All eight marketplace agents may search and save | S | Nothing |
| **ME3** About you | A shared list with a card, and pins for agents that may use memory | M | ME1 |
| **ME4** Memories with your message | The search, the note, the switch, and a free test of what gets shown | M | ME3 |
| **ME5** Memory routes | The four routes | S to M | ME3 |
| **ME6** Memory screen | The page under Profile, and Undo in the chat | M | ME5 |
| **ME7** Paid test, then switch on | Answers with and without the note, up to 5 USD. On only if answers get better. | S | ME4 and a model key |

```mermaid
flowchart LR
  ME1 --> ME3
  ME3 --> ME4 --> ME7
  ME3 --> ME5 --> ME6
  ME2["ME2, any time"]
```

**The test.** Our own set of about 40 messages with saved facts, some that fit and some that don't. The public benchmarks measure finding old chat lines, not better suggestions. Passing means: better answers where a fact fits, and no worse answers where none does.

**Later, tracked:** memories for messages sent while a run is working and for schedules, Space facts on the screen, a "used 2 memories" line in the chat, re-embedding after a model change, fading, erasing the memory of a deactivated person.

## 9. Answers

Roshan approved the design on 27 December 2026, with every recommendation below.

1. **The four routes:** yes, by name.
2. **Pinned facts go only to agents that are allowed to use memory:** yes, by name.
3. **Deleted words are gone at once, with no way back:** yes. An agent could replace the wrong fact, but you see that in the chat.
4. **A similar fact stops the save until the agent decides:** yes. It costs one short extra step, and two versions never live side by side by accident.
5. **If the paid test shows no gain:** the switch stays off and the rest ships.
