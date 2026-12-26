# Agents check and use apps: design

Lane `feat/agent-apps` · spec code `UA` · page https://claude.ai/artifact/QRVjNdymJnxpnSAWfaNnDo

Part 1 of the [approved scope](https://claude.ai/artifact/UpqLjYBPzwEMkvwPMkc2Bd). Read against VAM main `51058d0`, Squrell App main `c374a85` and the unreleased lanes it needs. Code was read, not run. Nothing is built yet.

**Approved on 24 December 2026 by the coordinator, under Roshan's delegation of the same evening,** with the recommended answers. Choices 1 and 2 in section 9 were made by the coordinator, not by Roshan, so he can still change them.

## 1. What it solves

An agent can build an app, but it can't press a single button in it. So broken buttons reach you, and "add the 450 taxi bill" can't go through the app. After this part, the agent tests every button on a throwaway copy, then uses the real app like you do, with its own name on each press.

## 2. How it works

```mermaid
flowchart TD
  ASK["You ask for an app"] --> BUILD["Agent writes the page, buttons and logic"]
  BUILD --> TRY["try_app: presses every button on a copy"]
  TRY -->|"a button fails"| BUILD
  TRY -->|"all work"| PUB["Published"]
  SAY["You say: add the 450 taxi bill"] --> USE["use_app: agent picks Add and fills in the values"]
  PUB -.-> USE
  USE --> OK{"VAM: does the button exist,<br/>and do the values fit?"}
  OK -->|"no"| NO["Refused. The agent is told which value is wrong"]
  OK -->|"yes"| Q{"Must you decide?"}
  Q -->|"yes"| CARD["Card: button, values and why it asks"]
  CARD -->|"deny"| NO
  CARD -->|"allow once"| RUN
  Q -->|"no"| RUN["The app's logic runs once, and is told an agent pressed"]
  RUN -->|"it worked"| SAVE["Data saved. Record says: your agent"]
  RUN -->|"it broke"| ERR["The agent sees the error"]
  YOU["You press a button, and it breaks"] --> FIX["Fix this: opens the chat with the error filled in"]
  FIX --> BUILD
```

**When must you decide?** In three cases:

1. The button is marked "ask first".
2. The button has no mark at all. This happens only in apps published before this change, because publishing now needs a yes or no on every button. **New, choice 1.**
3. Someone else's words are in the chat: a colleague's, a shared App's, an outside trigger's, or text that VAM flagged. **New, choice 2.**

**One press by an agent:**

```mermaid
sequenceDiagram
  participant You
  participant Agent
  participant VAM
  participant App as App logic
  Agent->>VAM: use_app, open Petty cash
  VAM-->>Agent: Its buttons, their values, and today's data
  Agent->>VAM: use_app, press Add (taxi, 450)
  VAM->>VAM: Values fit, marked free
  VAM->>App: Run Add, pressed by an agent
  App-->>VAM: Added, with the new data
  VAM-->>Agent: Added
  Agent->>VAM: use_app, press Delete (row 12)
  VAM-->>You: Card: let the agent press Delete on row 12?
  You->>VAM: Allow once
  VAM->>App: Run Delete, pressed by an agent
  VAM-->>Agent: Deleted
```

**One test:**

```mermaid
sequenceDiagram
  participant Agent
  participant M as Agent's machine
  participant C as Throwaway copy
  Agent->>M: try_app, with a list of presses
  M->>C: Copy the app, with today's data or empty
  loop Each press
    M->>C: Check the values, run the logic, draw the page
    C-->>M: Worked, or the error
  end
  M->>M: Delete the copy
  M-->>Agent: Result of each press, and buttons not pressed yet
```

The test runs fully inside the agent's own machine. So it sees files the agent has just written, needs no new message between VAM and the machine, and never counts as a real press.

| State of an agent's press | Next |
|---|---|
| Checked | Runs, waits for you, or is refused |
| Waits for you | Runs on "Allow once", otherwise refused or expired |
| Runs | Worked, refused by the app, failed, or timed out |

## 3. Data

**In the app's `page.json`, on each button's entry in `actions`:**

| Field | Type | Written by | Meaning |
|---|---|---|---|
| `description` | text, up to 200 characters | the agent that builds the app | What the button does, in one line |
| `askFirst` | true or false | the same | True: the agent needs your yes. False: it may press freely. Publishing needs one or the other. Missing, in an app published earlier: treated as true |
| A value of type `list` | `fields`, and `maxItems` up to 200 | the same | Many rows in one press. Rows hold plain values, not more lists |

**What the app's logic receives:** one new part, `by`, such as `{"kind": "agent", "name": "Squrell PA"}` or `{"kind": "person", "name": "Roshan"}`. VAM writes it. Old apps ignore it.

**In VAM's existing table of presses (`page_app_calls`):** two new columns, written only by VAM. `pressed_by` is person or agent, and old rows count as person. `run_id` says which run the agent was in. No new table.

## 4. Interfaces

**No new API route and no new API field.** There are two new tools for agents:

| Tool | Input | Answer | Kind |
|---|---|---|---|
| `try_app` | `path` to the app's `page.json`, `data` ("copy" or "empty"), up to 40 `presses` with a button and values | For each press: worked or the error, with the last error lines. Whether the page still opens. The final data. Buttons not pressed yet | Changes only the copy |
| `use_app`, no app named | nothing | The apps in this workspace | Reads |
| `use_app`, app named | `app` | Title, buttons with description, values and "ask first", and today's data | Reads |
| `use_app`, button named | `app`, `button`, `values` | The app's message and new data, or a clear error | Presses. Asks you first in the three cases above |

- Data in an answer is cut at 16 KB, and the agent is told which file holds the rest.
- `use_app` has room for one more option later: a read-only question about the data. That belongs to the data layer and is not built here.
- `use_app` gives the same errors as a press by you: wrong value (named), no such button, app busy, too many presses, logic failed, too slow.
- Buttons that call a connected tool (`effects`) are not pressed through `use_app`. The agent is told to call that tool itself, under that tool's own rules.
- VAM accepts `5.0` as a whole number. Agent tools send whole numbers that way, and today's check refuses them.

**In Squrell App:**

- **"Fix this"** appears beside an error when the app's logic broke, gave a bad answer or was too slow. It fills the chat box with the button, your values and the error. You press send. It doesn't appear when the app simply said no, such as "Amount is missing".
- **Which app you mean:** when an app is open beside the chat, a small tag with its name sits above the box. Your message then starts with a line such as `[App: Petty cash, apps/petty-cash]`. You can remove the tag. It is plain text, so VAM needs no change.

**The agent's app guide** changes too. Its step "test, then delete the database" goes away, and `try_app` takes its place. Today that step could delete the data of an app in use.

## 5. Permissions and safety

| Rule | How |
|---|---|
| Whose apps | Only your apps, in the workspace the agent is working in. No other workspace, no other person |
| Where the tools exist | In your own runs. Not in shared Apps. A background job works in a copy of the workspace, so it sees no apps |
| Who decides "may press" | VAM, from the published version. Never the app's logic |
| One yes, one press | "Allow once" is used up by that press. The card never offers "Always allow" |
| A block | An agent's permissions can deny either tool. If its rule for a tool is "ask", reading asks too |
| Speed | 30 presses a minute for the agent, counted apart from yours, so it can't lock you out |
| Size | 64 KB for all values in one press, as today |
| Tests | The copy's logic can't write to your workspace and has no internet. 120 seconds for all presses. Data over 64 MB: test with empty data |
| Text from an app | Treated as data, and scanned like text from connected apps |
| Receipt | Each agent press is listed as "pressed by the agent", with the button and the result |

### If a mark is missed

The agent that builds the app sets the marks, so this needs more than trust:

1. **Every button must say yes or no.** VAM refuses to publish an app with a button that has no mark. An app published earlier asks until the agent publishes it again.
2. **VAM refuses to publish a contradiction.** If the page asks people "Are you sure?" or shows the button in the danger colour, `askFirst` can't be false.
3. **VAM warns the builder** when a free button is named like delete, remove, send, approve or pay.
4. **You are told.** When it publishes, the agent says which buttons it may press freely and which ask you.

**The honest limit.** In your own workspace, "ask first" protects against mistakes, not against an agent that goes around it. The same agent can already edit the app's files and data directly. It becomes a real lock in team apps, which get their own workspace.

## 6. Failure paths

| What happens | Result |
|---|---|
| The logic crashes or is too slow | The agent gets the error. Nothing is retried by itself. The guide tells agents to save all rows together or none |
| One bad row in a list | VAM names the row and the value before anything runs |
| VAM restarts during a press | The row is marked failed. The agent is told to read the app before it tries again |
| The same call arrives twice | The first answer is returned. The button isn't pressed twice |
| You press while the agent presses | One at a time per workspace, as today |
| You press while a test copies the data | The copy waits for your press to finish |
| Nobody answers the card | It expires like any approval, and nothing is pressed |
| The agent loses access, or the app is deleted | Refused, with the reason |
| The machine dies during a test | Only the copy is lost |

## 7. What it changes in existing designs

| Existing design | Change | |
|---|---|---|
| Page apps: only the owner may press | Extends: also the owner's agent | **Approved in the scope** |
| Page apps: button list, logic input, limits | Extends | **Approved in the scope** |
| Approval card | Builds on. Same pattern as the card for a background job, which is also used up once | |
| Always allow: whose words are in the chat | Builds on its check. Now it also decides about app buttons | **Choice 2, made by the coordinator** |
| Agent's app guide, test step | Replaced | |
| Outside actions (`effects`) | No change | |
| Data layer | Builds on. Agent presses use the same path as yours, so its versions will cover them | |
| Only published logic runs | No change here. It comes with team apps | |

**Unreleased lanes it needs.** `feat/agent-apps` is cut from main, then takes these in. I tried the merges. Squrell App merged cleanly. VAM has small conflicts in the app guide, `page_publish.rs` and the workstream index.

| Lane | Why |
|---|---|
| `feat/always-allow` | The check on whose words are in the chat |
| `fix/app-repairs` | Its new text in the app guide |
| `fix/chat-order` | It changes the app guide and publishing too |

This lane must therefore be released after those three, or together with them.

## 8. Phases

Lane `feat/agent-apps`, in both repos. Requirement ids start with UA.

1. **UA1, button settings:** description, "ask first", lists of rows, and the logic is told who pressed. VAM checks them at publish. Size M. Needs only the three lanes above.
2. **UA2, `use_app`:** the agent lists, reads and presses, with the card and the record. Size M. After UA1.
3. **UA3, `try_app`:** the test on a copy, and the new test step in the guide. Size M. After UA1, beside UA2.
4. **UA4, Squrell App:** "Fix this", and the tag that names the app. Size S. Needs nothing from UA1 to UA3.
5. **UA5, the ten-app test:** Beast and Lite build ten small apps on a build without Part 1 and on one with it. Up to 5 USD, already approved. Size S to M. After UA2 and UA3. It needs a model key, so it runs on GitHub Actions once the billing lock is gone.

**Later, tracked:** refusing to publish an untested app (if the ten-app test shows agents skip the test), using apps in another workspace, letting you change the marks on a screen, tables with many rows on the page itself, and questions about the data.

## 9. Questions

1. **Should a button with no mark ask you first? Decided by the coordinator, Roshan can change it:** yes, but only in apps published before this change. A new app must mark every button yes or no, so it asks only where it is marked.
2. **Should every press ask when someone else's words are in the chat? Decided by the coordinator, Roshan can change it:** yes. It is the same rule you approved for "Always allow". Your own chats and schedules are not affected.
3. **Should "Fix this" send at once?** Decided: no. It fills the box, so you can add a word and you control the cost. "Change this" works the same way today.
4. **May an agent use apps in other workspaces?** Decided: not in this part.
5. **Must an app be tested before it can be published?** Decided: not yet. The guide tells the agent to, and the ten-app test shows if that is enough.

## 10. Confirmed

Confirmed by the coordinator for Roshan. Next: the specs for UA1 and UA4. Roshan, if you want choice 1 or 2 the other way, say so and the spec changes.
