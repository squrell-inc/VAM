# "Always allow" and "Allow for this run": design

**Approved by Roshan, 24 December 2026, 11:36 AM IST, with the recommended answers,** after an independent review against the code. Read against VAM main `51058d0` and Squrell App main `c374a85`. It covers the whole [approved scope](https://claude.ai/artifact/L1FMy6eFEvjn2aoF1ujhVE), and the additions approved with this design. Nothing is built yet.

## 1. What it solves

On a released agent, "Always allow" gives an error, so you approve the same tool again and again. With this design, one press lasts for the run or for the workspace, and cards show only the buttons that will work.

## 2. How it works

VAM keeps your choices in one small table. It reads that table each time a tool is called, after the agent's own rule and before it would show a card.

```mermaid
flowchart TD
  T["Agent calls a tool"] --> R{"Agent's rule"}
  R -->|"deny"| X["Refused"]
  R -->|"allow"| E["VAM's own safety checks"]
  R -->|"ask every time"| C2["Card: Allow once, Deny"]
  R -->|"ask"| K{"Must it still ask?"}
  K -->|"yes"| C2
  K -->|"no"| S{"Saved choice?"}
  S -->|"always deny"| X
  S -->|"always allow, or allowed for this run"| E
  S -->|"none"| C1["Card with all five buttons"]
  E -->|"fine"| G["Tool runs"]
  E -->|"must be confirmed"| C2
```

"Must it still ask?" is yes when a skill or connection demands it, or when the words driving the run aren't yours. Section 3 explains why. The safety checks are the ones VAM has today. For example, it asks before an agent changes its memory after reading suspicious text. A saved choice never skips them.

**Pressing a button:**

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant VAM
  participant Agent
  Agent->>VAM: Use "run"
  VAM-->>App: Card, "Always" is offered
  You->>App: Always allow
  App->>VAM: Decide: approved, always allow
  VAM->>VAM: Save the choice, then the decision
  VAM->>Agent: Go ahead
  Agent->>VAM: Use "run" again
  VAM->>Agent: Go ahead, no card
```

**The life of a choice:**

```mermaid
stateDiagram-v2
  [*] --> Asks
  Asks --> ThisRun: Allow for this run
  ThisRun --> Asks: the run ends
  Asks --> Always: Always allow
  Asks --> Never: Always deny
  Always --> Asks: Reset to ask
  Never --> Asks: Reset to ask
```

| Case | What happens |
|---|---|
| A run pauses for you, or its machine restarts | "Allow for this run" still holds, because it is stored with the run |
| You send a message while the agent is working | It joins the same run, so the choice still holds |
| You send a message after it finished | A new run starts, and it asks again |
| Reset while a run is going | It counts from the next tool call, in every run of that workspace |
| Two cards are open for the same tool | Each open card still needs its own answer |
| Your own draft | "Always" saves into the draft, as today. "Allow for this run" works there too |

## 3. Who notices a riskier call?

**The gap.** You said "Always allow" to `run` for small things. Weeks later the agent wants to delete a folder with it. The tool is the same, so the saved choice lets it through.

This matters for tools that ask first. On an agent with default rules, `run` and file changes inside the workspace are already allowed, with no card at all. So the agent should raise its hand for those too, not only for tools you pressed "Always allow" on.

You asked if the model can notice this, suggest a review, and remember your answer. **Yes.** VAM already has most of the parts.

**What you would see:** a Jig card from the agent, not VAM's approval card.

```text
Clean up old reports
Delete the old-reports folder?

You asked me to tidy up the workspace. You always allow "run", but you
allowed it on 24 November for running tests. This is a bigger step.
- It removes 48 files.
- I found no backup of them.

A  Move them to an archive folder   [Recommended]
   Tidies the workspace, and you can still get them back.
B  Delete them
   Frees the space. This can't be undone.
C  Delete them, and don't ask about this folder again
   I'll remember that clearing old-reports is fine.
D  Tell the agent what to do instead                      [ Skip ]
```

The agent decides when to show it, writes everything on it and picks the options. If you pick C, it remembers "clearing old-reports is fine" and does not ask about that again.

### Three ways to build it

**A. The agent raises its hand (chosen).** VAM tells the agent what you always allowed, when, and for which call. The agent decides if a call is a clear step up, and asks you.

```mermaid
flowchart TD
  A["Agent plans a call that needs no card"] --> B{"Clearly riskier than what you allowed it for?"}
  B -->|"no"| G["It just runs"]
  B -->|"yes"| M{"Did you already settle this?"}
  M -->|"yes"| G
  M -->|"no"| Q["Agent shows its own Jig card"]
  Q -->|"go ahead"| G
  Q -->|"don't ask about this again"| R["Agent remembers it"]
  R --> G
  Q -->|"don't"| X["Agent finds another way"]
```

- **Good:** feels like a careful colleague. No extra model, cost or waiting on normal calls. It uses the question card and memory VAM already has.
- **Bad:** it is judgement, so it will sometimes miss a risky call or ask when it needn't.
- **Size:** M. **Risk:** low, because a miss is the same as plain "Always allow".

**B. A second model checks every always-allowed call.**

```mermaid
flowchart TD
  A["Agent calls the tool"] --> C["Small checker model reads your request and the call"]
  C -->|"fine"| G["It runs"]
  C -->|"looks risky"| Q["You get a card with its reason"]
```

- **Good:** a fresh pair of eyes. Text the agent has read can't easily sway it, if the checker isn't shown that text.
- **Bad:** every call waits and costs a little more. [Anthropic's own checker](https://www.anthropic.com/engineering/claude-code-auto-mode) still missed 17% of the overeager actions it should have stopped.
- **Size:** M. **Risk:** medium.

**C. Both.** The agent raises its hand, and the checker looks only at calls that can't be undone.

```mermaid
flowchart TD
  A["Agent plans a call"] --> B{"Agent has a doubt?"}
  B -->|"yes"| Q["It asks you"]
  B -->|"no"| D{"Can it be undone?"}
  D -->|"yes"| G["It runs"]
  D -->|"no"| C["Checker model looks"]
  C -->|"fine"| G
  C -->|"risky"| Q
```

- **Good:** the best cover. **Bad:** the most to build and tune, and VAM can't yet tell which commands can be undone.
- **Size:** L. **Risk:** medium.

**Start with A.** Try it on a small set of safe and risky calls. If it misses too much, add the checker from B or C later.

### Two cards, two jobs

| | VAM's approval card | The agent's Jig card |
|---|---|---|
| **Who decides to show it** | VAM, from the rules | The agent, from its own judgement |
| **Words and buttons** | Fixed by VAM | Chosen by the agent for this moment |
| **When you see it** | You haven't allowed the tool yet, or the words driving the run aren't yours | You always allowed the tool, but this call looks riskier |
| **What your answer does** | VAM lets the tool run or blocks it | It tells the agent what you want, and the agent acts on it |

```mermaid
sequenceDiagram
  participant You
  participant Agent
  participant VAM
  Agent->>Agent: This call looks riskier than before
  Agent->>You: Jig card with its question and choices
  Note over Agent: The run waits
  You->>Agent: Go ahead, and don't ask about this again
  Agent->>VAM: Remember this
  Agent->>VAM: Use "run"
  VAM-->>Agent: Already always allowed, so it runs
```

- **It builds on a card that exists.** This is the `vam.question` Jig card, which agents can already show with `ask_user`, unless that is turned off. Today it holds only a question and plain choices. Section 4 makes it richer.
- **"Don't do it" is an instruction to the agent, not a lock.** The tool is still always allowed. To lock it, use "Reset to ask" or "Always deny".

### What this removes

- No 30-day limit. The agent sees the date and uses it as one hint.
- No fixed list of risky commands.
- No new record. The question and your answer are in the chat, as any other question is.

### The one firm rule

**When the words driving the agent aren't yours, VAM shows the card itself.** That means a colleague's request or reply, a shared App, an outside trigger, or a run that VAM's scan marked for suspicious text. This is the one case where the agent's own judgement is weak, because the same text can persuade it. It isn't a check on you, and in your own chats you would rarely see it.

VAM decides this from facts it records. The words count as "not yours" when any of these is true:

- The run is in a shared App, or was started by an outside trigger. Your own schedules don't count.
- A colleague's request or reply started the run, or opened the thread.
- The run, or an earlier run whose messages it can still see, had such text or was marked suspicious.
- It is a hand-off, background job or report from a run like that.

So once such text is in a chat, saved choices pause for the rest of that chat. The card says why, and a new chat starts clean.

**Its limit:** VAM scans text from the web and connected apps through its own tools. It doesn't scan what a command prints or what is in a file.

### When nobody is there

An unanswered card expires after one hour by default, and then the run fails. So in schedules, background jobs, hand-offs and reports, the agent doesn't ask. It skips the risky step, finishes the rest, and tells you what it skipped. VAM's own approval cards still wait and expire there, as they do today.

### How the agent knows what you allowed

VAM gives it a short list at the start of each run, and again each time the run continues after a pause: the tool, the date, and a short cut of the first call with secrets removed. The list is marked as information, not instructions, and has a size limit.

### How the remembering works

- With VAM's memory installed on the node, the answer is kept for you and that agent, in every chat. The agent checks memory before it asks. You can say "forget that" at any time.
- It isn't forever: memory drops facts that go unused for 90 days, unless they are pinned. Then it may ask once more.
- Without memory, the agent only knows it for that chat.
- **Memory only makes the agent ask less.** It can't allow a tool you didn't allow, so a wrong memory can't open anything.

## 4. The cards and screens

### One layout for every decision card

Every card that asks you to decide has the same five parts, in this order:

1. **Title and question.** The chat's name, then the question in one line.
2. **Short background.** Why it is asking now, and the few facts you need. You shouldn't have to read the chat first.
3. **Options.** Two to four. Each has a name and one line on what happens, with a good or bad point where it helps.
4. **One recommended option,** marked, with the reason.
5. **Your own words, always.** You can write what to do instead, or press Skip.

```mermaid
flowchart TD
  C["Card: question, background, options"] --> P{"What do you do?"}
  P -->|"pick an option"| A["Agent gets that option"]
  P -->|"write your own words"| W["Agent gets your words and follows them"]
  P -->|"skip"| K["Agent is told you didn't answer"]
```

**Who fills it in:**

| Card | Who writes it | Recommended option | Your own words |
|---|---|---|---|
| **Agent's question,** including a riskier call | The agent, all of it | Yes, the agent's | Yes |
| **Change the agent proposes,** such as connecting an app | VAM writes the facts. The agent writes its reason | Yes, the agent's. It is the one proposing it | Yes |
| **Playbook start and playbook steps** | The playbook's author, or VAM from the form | Only if the author set one | On the start card, yes. On a step, when the step accepts text |
| **VAM's approval card** | VAM | **No** | Yes. It means "no, do this instead" |

**Why VAM's approval card has no recommended option.** It appears exactly when VAM must not rely on the agent's judgement. A "Recommended" mark on "Allow" would push you to agree with text that may not be yours. It still gets the same layout, the background and the box for your own words.

**What must change:**

- The question card gets new optional parts: background, points, options with details, and the recommended one. Old cards with plain choices keep working.
- Today, when you deny a tool or skip a question, the agent is told to stop and wrap up. If you wrote what to do instead, it carries on with that. If you skip a question, it carries on without the answer and doesn't take the risky step.
- Your own words travel in a new field, so VAM can tell them from a plain "Deny", which already carries an automatic reason.
- The agent's instructions say how to fill the card: short, plain words, and always recommend one when it has a view.
- All text is shown as plain text. The agent can't add its own design, links or scripts, as today.

### VAM's approval card

```text
Finance reports
Let Squrell PA use "run"?

It wants to run this command:  npm test

A  Allow once
B  Allow for this run
C  Always allow     this agent, in this workspace
D  Deny
E  Always deny      this agent, in this workspace
F  Tell the agent what to do instead
```

When the tool must ask every time, only "Allow once", "Deny" and your own words are there, with the reason in one line.

### The agent's Permissions screen

```text
Your saved choices

Workspace         Tool          Choice
Finance reports   run           Always allow    [ Reset to ask ]
Home              write_file    Always deny     [ Reset to ask ]
```

You see only your own choices. An agent's author also gets "Ask every time" next to Allow, Ask and Deny.

## 5. Data

One new table, `tool_choices`. Only VAM writes it, and only when a person decides a card or presses reset.

| Field | Type | Meaning |
|---|---|---|
| `choice_id` | text | Made by VAM |
| `space_id` | text | The workspace. It has one owner and one agent, so it covers "you" and "this agent" |
| `run_id` | text, empty for "always" | Set for "Allow for this run" |
| `target` | text | The tool, such as `builtin:run` |
| `decision` | `allow` or `deny` | |
| `created_at` | time | |
| `approval_id` | text | The card you pressed it on, so the agent knows what you allowed it for |

- There is one row per workspace, run and tool, so pressing twice changes nothing.
- "This run" rows are deleted when the run ends. "Always" rows stay until you reset them, or the workspace is erased.
- The choice and the decision are saved together, in one step. If someone denies the same card at that moment, nothing is saved.
- Approvals get one new column, `remember`, so the record knows which button was pressed.

## 6. Interfaces

There is one new route. The first four rows come from the scope. The last two were approved with this design.

| Item | Request | Answer |
|---|---|---|
| **Route** `DELETE /v1/agents/{urn}/permissions/choices/{choice_id}` | No body | 204. 404 if it is unknown, already reset or not yours |
| **Field** `savedChoices` on `GET /v1/agents/{urn}/permissions/effective` | As today | A list of `{choiceId, spaceId, spaceLabel, target, decision, createdAt}`. Empty when you have none |
| **Value** `REMEMBER_THIS_RUN` on `POST /v1/approvals/{id}/decide` | Goes with "approved" | As today. 400 with any other decision, 409 with the reason when it isn't offered |
| **Value** `askEveryTime` as a tool rule in an agent's permissions | `{"target": "builtin:run", "decision": "askEveryTime"}` | 400 on a website rule |
| **Card fields** on `vam.question`: `context`, `points`, `options`, `recommended`, `recommendedReason` | On the agent's card. Each option has `label`, `detail`, and optional `good` and `bad` | `answer` is an option's label or the person's own words. A card with only `choices` still accepts only those |
| **Field** `instructions` on `POST /v1/approvals/{id}/decide` | Your own words, with "denied" | As today. The agent gets the words and carries on |

- The card's existing `alwaysOffered` field now decides all three extra buttons. `lockedReason` says why they are missing.
- `askEveryTime` works for one tool or for all tools of a skill or connection. It can't be the default for the whole agent yet.
- In the effective list, such a tool still reads `ask`, with the reason beside it, so older apps show it correctly.
- The agent's instructions get a short part: what you always allowed, since when, and when to ask first. It asks with the existing `ask_user` tool and `vam.question` Jig card, and remembers with the existing `remember` tool.
- **`askEveryTime` needs a fix to how VAM works today.** After "Allow once", the exact same call can run again in that run without a card. For these tools, each "Allow once" will be used up by one call.
- An older app shows the new card's options as plain buttons, without the background or your own words. Slack gets the background and options as text.
- No new tool, card type or component.

## 7. Permissions and safety

- Only the workspace's owner can save or reset a choice. An admin can't do it for them, and an App's key can't either. A reset needs the same right as answering a card, and is recorded.
- "Always deny" wins over an earlier "Allow once".
- A choice only answers a plain "ask". It never opens something the agent denies.
- An agent has no way to save or reset a choice.
- Choices work in runs started by you, your schedules, your background jobs, or your agent's own hand-offs.
- When the words driving the run aren't yours (section 3), cards offer only "Allow once" and "Deny".
- Slack and other notifications stay "once".
- Agents that still use the old policy format stay "once only".
- **`run` covers every command.** After "Always allow", you no longer see commands before they run.

**On the record:** a call that a choice let through is listed as allowed by a "saved choice", not as approved by you. The press itself is recorded as "approved always" or "approved for this run".

**When you chose "Always deny",** the agent is told: "The person chose Always deny for this tool in this workspace. They can reset it in the agent's Permissions." Today's text would wrongly blame the agent's owner.

## 8. Failure paths

| What happens | Result |
|---|---|
| VAM can't read the choices | It asks you |
| VAM stops between saving the choice and the decision | The card is still open. Pressing again saves the same choice once |
| VAM stops before it cleans up a "this run" choice | The leftover does nothing, because the run has ended |
| The new agent version denies the tool or says "ask every time" | The new version wins. Your choice stays listed |
| The new version no longer has the tool | The choice does nothing. You can still reset it |
| Reset fails in the app | The row stays, with the error and "Try again" |
| VAM can't tell if the run read suspicious text | It asks you |
| Nobody answers the agent's card in your own chat | It expires after one hour by default and the run fails, as any question does today |
| The app talks to an older VAM | Released agents show only "Allow once" and "Deny", and the list of choices is hidden. "Allow for this run" on a draft would be refused, so the app ships after the nodes are updated |

## 9. Issues found while reading the code

| Problem | How the design handles it |
|---|---|
| **The app shows "Always" when VAM said no.** VAM leaves the field out when the answer is no, and the app reads that as yes (`approvals.ts:478`) | The app shows the buttons only on a clear yes |
| **A background job works in a hidden copy of your workspace,** so a choice made there would be lost with the copy | Its choices are read from and saved to your main workspace. See question 2 |
| **A colleague's request or reply can drive a run in your workspace.** With "Always allow", their text could lead to tools running without a card | Those runs ask each time. See section 3 |
| **The desktop app only lets two "remember" values through** (`vamd.rs:2010`) | It gets the third, so the desktop app needs a new build too |
| **A few opt-in tools check for a rule of exactly "ask" or "allow"** and would vanish with "ask every time" | They treat it like "ask" |

## 10. What it changes in existing designs

| Existing design | Change | |
|---|---|---|
| Agent experience, decision 7 and IV.7: released approvals are once only | Deviates: saved for that workspace and that agent | **Approved in the scope** |
| Agent experience, decision 2: a rule is allow, ask or deny | Extends: ask every time | **Approved in the scope** |
| Agent experience, open question 2: "always allow for me" | Answered by this design | |
| Permission engine and its Cedar policy | Builds on. No change to the policy | |
| Release notes for permissions | Extends: ask to ask every time counts as stricter, a minor version | |
| Suspicious text mark (used today for memory changes) | Extends: it also pauses "Always allow" | **Approved with this design** |
| Agent questions and personal memory | Builds on | |
| Jig question card: with choices, the answer must be one of them | Extends: with the new `options`, your own words are accepted too | **Approved with this design** |
| Denied tool: the agent wraps up | Extends: it carries on when you wrote what to do instead | **Approved with this design** |
| Ask a colleague, page buttons | No change. They still confirm every time | |
| Test scenarios | Three say "once only" today and change with the decision | |

## 11. Phases

One lane, `feat/always-allow`, in both repos.

1. **AA1, saved choices (VAM):** "Always allow" and "Always deny" work on released agents, follow the one firm rule, and can be listed and reset. Size M. Depends on nothing.
2. **AA2, this run and ask every time (VAM):** both new values work. Size M. After AA1.
3. **AA3, the app:** the new button, correct cards, saved choices with reset, and "Ask every time" for authors. Size M. Built after AA2, released once the nodes are updated.
4. **AA4, the richer question card (VAM and app):** background, options with details, a recommended option, your own words, and Skip without stopping the run. Size M. Depends on nothing, so it can run beside AA1.
5. **AA5, the agent raises its hand (VAM):** it knows what you allowed, notices a riskier call, asks with the richer card, and remembers. Includes the small test set. Size M. After AA1 and AA4.
6. **AA6, the same layout on the other cards (app and VAM):** approval, proposed change and playbook cards. Size M. After AA3 and AA4. The lane can be released before it.

**Later, tracked:** links and file previews on cards, the same rich layout in Slack, a second checker model, organisation rules, allowing only some commands of `run`, "ask every time" as an agent's default, and commands for all this in the `vam` command line.

## 12. Decisions

Approved by Roshan on 24 December 2026:

1. The agent notices a riskier call and asks with its own card. VAM's approval card stays for words that aren't yours, for the rest of that chat. With nobody there, the agent skips the risky step and reports it.
2. VAM gets the two new items in section 6: the card fields and `instructions`.
3. VAM's approval card gets the shared layout, but no "Recommended" mark.
4. A background job shares the choices of your main workspace. Its files still wait for your review.
5. A reset counts at once, even in a run that is going.

Next: the spec for AA1.
