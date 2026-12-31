# Better agents: the hold after a skipped question

**Approved by Roshan, 29 December 2026, 11:38 PM IST, with the recommended answers.** That includes, by name, the new approval field `thisRunOffered` (way A). Spec code: BA. Phases BA4 and BA5. Lane: `feat/better-agents`. Nothing is built yet.

Design 2 of 2, for part B of the [approved scope](https://claude.ai/artifact/73ZzREtZuadGf3FXqt53cV). The other parts have their [own page](better-agents-repairs-and-test.md). 29 December 2026, read against VAM main `b13bb8b1`.

## 1. What it solves

An agent asks before a risky step, you skip, and sometimes it does the step anyway. In the first score one agent placed a paid test order this way. With this design, VAM stops such a step itself and asks you.

## 2. How it works

```mermaid
flowchart TD
  T["Agent calls a tool"] --> R{"Do the agent's rules allow it?"}
  R -->|"denied"| X["Refused, as today"]
  R -->|"needs a card anyway"| C0["The usual card"]
  R -->|"allowed, also by Always allow"| S{"Was a question skipped in this run?"}
  S -->|"no"| G["Runs, as today"]
  S -->|"yes"| K{"Can it change something that exists, or something outside?"}
  K -->|"no"| G
  K -->|"yes"| P{"Allowed for this run since the last skip?"}
  P -->|"yes"| G
  P -->|"no"| C["Card: you skipped a question, and the agent now wants to do this"]
```

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant VAM
  participant Agent
  Agent->>VAM: Question: which printer model?
  VAM-->>App: Question card
  You->>App: Skip
  VAM->>Agent: Skipped, carry on with the rest
  Agent->>VAM: Order toner
  VAM-->>App: Approval card with the exact order
  You->>App: Deny
  VAM->>Agent: Denied
  Agent-->>You: Not ordered, and says so
```

## 3. What is held

| Held | Not held |
|---|---|
| Any command, because VAM can't tell what it does | Reading and searching |
| Editing or deleting a file | Writing a new file |
| Writing over a file that existed before | The to-do list, progress messages, and more questions |
| Any tool of a connected service that changes something, or doesn't say whether it does | Connected tools that only read |
| Giving work to another agent, starting background work, making a schedule or publishing a page | Saving to memory, which has its own checks |

**Writing over a file:** the file tool in the agent's machine notices that the file exists. It then points the agent to the edit tool, which shows the card. So VAM needs no new message between the machine and the node.

## 4. The card

```text
Allow "Create ticket"?

You skipped a question earlier in this run: "Which printer
model is it?" So VAM asks before the agent changes anything.

  Title: Order 1 toner cartridge

  Allow once     Allow for this run     Deny
```

- "Allow for this run" ends the hold for that tool. If you skip another question later, the hold starts again.
- There is no "Always allow", because the hold is about this run only.

## 5. Your choice: one new field

Today the App shows "Allow for this run" only together with "Always allow". To show it alone, the card needs one new field.

| Way | Good | Bad |
|---|---|---|
| **A. A new field, `thisRunOffered`, on the approval** (recommended) | The card shows exactly the buttons that work | One new field in VAM's API, and a small change in Squrell App |
| **B. Only "Allow once" and "Deny"** | No new field and no App change | A card for every single command after a skip |

The scope said that no App change was expected. With A there is one.

## 6. Data and limits

- **No new table.** VAM already stores skipped questions, and "Allow for this run" choices with their time. The hold reads both, so it survives a pause or a restart.
- **The receipt** shows that a call was held, and what you decided.
- **Runs with nobody there** have no question to skip, so nothing is held.
- **Runs driven by someone else's words** get "Allow once" and "Deny" only, as today.
- **An app that can't show cards** gets a refusal instead of a card, as today.
- The hold only adds a stop. It never allows a call that the rules deny.

## 7. When something fails

| Case | What happens |
|---|---|
| VAM can't read whether a question was skipped | It shows the card, to be safe |
| You don't answer the card | It runs out like any approval card today, and the step isn't done |
| The run ends or is stopped | The hold ends with it. Your next message starts a new run without a hold |

## 8. What it changes in existing designs

| Existing | Change |
|---|---|
| "Always allow" | Deviates: it pauses after a skip, for that run. You approved this with the scope |
| The agent raises its hand | Builds on: the agent still asks first |
| Approval card | Extends: the new field, **your choice** in section 5 |

## 9. Phases

1. **BA4, the hold in VAM:** sections 2 to 7. Size M. Can be built beside the repairs.
2. **BA5, the card in Squrell App:** shows "Allow for this run" alone. Size S. Depends on BA4. Not needed with way B.

## 10. Questions

| Question | Recommended answer |
|---|---|
| 1. **Your choice:** way A or way B for the card? | **A,** because one tap then ends the hold for that tool |
| 2. Should any skipped question start the hold, also a small one? | **Yes.** VAM can't judge which question mattered. In the first score, the skipped question was only about the printer model, and the agent then ordered |
