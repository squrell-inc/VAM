<!-- Approved design, page: https://claude.ai/artifact/AtDs5tCuvprdHKuYzEsGBy. The code is in vam-marketplace, lane feat/assistant. -->
# An assistant that fits you: design

You choose what your morning round asks, when it runs and how the list looks. Once a week the assistant suggests a few changes. This page covers Part 1 of the [approved scope](https://claude.ai/artifact/Mw15V3BZ7iQnZVYyRwWwvs). Your own skills and playbooks come in a later lane, after two weeks of use.

**Approved by Roshan on 27 December 2026**, with all four recommended answers. Read against VAM `feat/chores` `9c616c3f` and vam-marketplace `feat/chores` `3dedf59`. Code was read, not run. Nothing is built yet.

> **What I found in the code**
>
> 1. **No VAM change is needed, and no new route or record.** Everything here is a new version of Squrell PA.
> 2. **Everything can be built and tested before the ten-day Today trial ends.** Only switching it on waits.
> 3. **"Stays silent" is not fully possible yet.** VAM sends a notice after every scheduled run, also when there is nothing to suggest (choice 1).

## 1. What it solves

The morning round always asks WeTrack and mail, in fixed words, and the Today app refuses any other source. After this, "add Jira, drop WeTrack" is one sentence and one card.

## 2. How it works

```mermaid
flowchart TD
  U["You: add Jira, drop WeTrack"] --> F{"An agent that reads Jira,<br/>and you may use it?"}
  F -->|"no"| X["Tells you what is missing,<br/>or where to request access"]
  F -->|"yes"| T["Asks it once"]
  T --> SH["Shows the lines it would add"]
  SH --> Y{"You say yes?"}
  Y -->|"no"| K["Nothing changes"]
  Y -->|"yes"| C["Card: the round's new text"]
  C -->|"you approve"| D["The next round asks mail and Jira"]
  P["You: customers first, five lines"] --> M["Saved in memory"]
  M --> D
  W["Weekly review"] --> S["At most three suggestions"]
  S --> Y
```

**Where each choice is kept**

| Your choice | Kept in | You approve it with |
|---|---|---|
| Which sources, what to look for, what time | The schedule's own text | The card that schedules already show |
| Order, length, what to leave out | Memory | Your own words in the chat |
| Another scheduled job, such as a Friday summary | Its own schedule | The same card |

Nothing is kept in a file, because the assistant can change files without asking you.

**Adding a source, step by step**

```mermaid
sequenceDiagram
  participant You
  participant PA as Squrell PA
  participant J as Jira agent
  participant V as VAM
  You->>PA: Add Jira to my morning list
  PA->>V: find an agent that reads Jira
  V-->>PA: Jira agent, you may use it
  PA->>J: read only: what needs me now? (you allow it)
  J-->>PA: four tickets
  PA-->>You: These four would be on your list. Add Jira?
  You->>PA: Yes
  PA->>V: change the schedule
  V-->>You: card with the new text
  You->>V: Approve
  Note over PA,J: next workday
  PA->>J: the same question, with today's date
  J-->>PA: tickets
  PA->>PA: read your preferences, save and sort the list
```

You answer after the test because VAM refuses schedule changes in the turn that brings a report. Only a turn that you start may change a schedule.

**The weekly review.** You approve this schedule once. The assistant offers it when you set up Today, or after your first change. It runs on Fridays at 16:00.

```mermaid
flowchart TD
  R["Friday review"] --> A["Reads your taps in Today, your chats in this workspace,<br/>your schedules and preferences"]
  A --> E{"A clear pattern?"}
  E -->|"no"| N["One line: nothing to suggest"]
  E -->|"yes"| P["At most three suggestions,<br/>each with its reason and count"]
  P --> Q["You: yes to 1 and 3, no to 2"]
  Q --> Y["1 and 3 are done,<br/>with a card where one is needed"]
  Q --> O["2 is remembered<br/>and not suggested again"]
```

| It sees | It may suggest |
|---|---|
| "Not a task" on three or more items of one kind in two weeks | Leave that kind out |
| A source that brought nothing you started in ten workdays | Drop it |
| You asked for the same thing in three chats | Make it a schedule |
| Two preferences that disagree, or an old one | Drop one |

**A source's life**

```mermaid
stateDiagram-v2
  [*] --> Tested: asked once
  Tested --> Asked: you approve the card
  Tested --> [*]: you say no
  Asked --> Asked: no report, the page says since when
  Asked --> Dropped: you approve the card
  Dropped --> Asked: you add it again
```

## 3. Data

No new table in VAM. The schedule's text gets a list of sources. This is what you see on the card:

```text
Today. Load the squrell-today skill and follow its steps for a morning fire.
Sources:
- mail | Executive assistant | messages | mail that waits for my answer, and today's meetings
- jira | Jira agent | tickets | my tickets that are overdue, due in two days or blocked
```

| Part of a line | Rule |
|---|---|
| Name | 1 to 20 small letters, digits or `-`. `you` is taken |
| Agent | The full agent id is also in the text. Several sources may use one agent |
| Kind | `messages`: comes back after Done if it is reported again on a later day. `tickets`: comes back only with a new due day |
| What to look for | At most 300 characters |

**No list means WeTrack and mail,** so rounds that exist today go on as they are. How a report must look stays in the skill, so fixes still reach you.

| Where | Change | Who writes it |
|---|---|---|
| Today app, `meta` table | The sources of the last round: name, label, kind | The `new_day` button |
| Today app, `items.source` | Any name from that list, or `you` | The `add` button |
| Memory | Preferences that begin with "For my Today list:", and each "no" to a suggestion | `remember`, only while you are in the chat |

## 4. Interfaces

**No new route and no new VAM tool.** What changes in the Today app and its messages:

| Piece | Now | New |
|---|---|---|
| Button `new_day` | No input | Optional `sources`: at most 6 rows of name, label and kind. Left out: as before |
| Button `add` | `wetrack`, `mail` or `you` | Any source of the last `new_day`, or `you` |
| Page note "not updated since" | Two fixed notes | One for each source |
| A report's lines | `ITEM`, then the id | `ITEM`, then the source, then the id. So one agent can report for mail and Teams together |
| `SPRINT` and `MEETING` lines | Fixed for two agents | One `NOTE` line that any source may send |

| Refusal | When |
|---|---|
| "jira is not a source of this list" | A row for a source that you didn't approve. Nothing is saved |
| "at most 6 sources" | Too many rows in `new_day` |

**Tools it uses, all existing**

| Tool | For | Asks first? |
|---|---|---|
| `memory` | Finding the agent, reading preferences | No |
| `remember` (new for Squrell PA, approved) | Saving a preference | No, but with a card when outside text is in the chat |
| `delegate_run` | The test and the round | Yes, or "Always allow" |
| `schedule_create`, `schedule_update` | Sources, times, own jobs, the review | Always |
| `use_app`, `read_threads`, `schedule_list` | The review's facts | No |

A new skill in the listing, `squrell-yours`, holds the steps for preferences, own schedules and the review. It is loaded only when needed. Sources stay in `squrell-today`.

## 5. Permissions and safety

- **Nothing changes without your yes.** In a scheduled run VAM itself refuses `remember` and schedule changes, so the review can only suggest.
- **It learns only from you:** your taps and your messages. Titles of mails and tickets are read as data.
- **A preference changes only order, length and what is left out.** It can't start an action, add an agent or change a permission.
- **Nothing disappears unseen.** The morning message says "Left out: 3 build alerts".
- **Only agents you may use.** Every question in a round is read only.
- **Limits.** Four agents a round, as in VAM today. Six sources, ten items for each agent's report, three suggestions a week.
- **Receipts** are as today: each run lists its hand-offs and memory use.

## 6. Failure paths

| What happens | Result |
|---|---|
| No agent for this source | It says so. Nothing changes |
| The test fails or brings nothing | It shows that, and asks if you still want the source |
| You lose access to an agent, or it is removed | That part is missing. The morning message says why and offers to drop it |
| A dropped source still has open items | It asks: close them or keep them? Until then they stay |
| A source line can't be read | That source is skipped and named. The others go on |
| The app in your workspace is the older one | It offers the app update first, with a card. Your list is kept |
| Memory is not installed on the node | Sources and times still work. It says that it can't keep preferences |
| The schedule's text is changed | VAM starts a new Today thread, and the 90 days begin again |
| A review run fails | You get VAM's usual notice. Nothing is lost, and next week's review covers it |

## 7. What it changes in existing designs

| Design | Effect | |
|---|---|---|
| Today: fixed sources, times and words | Deviates: they become defaults | Approved in the scope |
| Squrell PA may not use `remember` | Deviates | Approved in the scope |
| Weekly review schedule | Extends | Approved in the scope |
| Today: the numbers of the trial | Used as is, for all sources | |
| [Memory](https://claude.ai/artifact/Wzj87Fz5kutvrV2W4RwLE7), same lane | Builds on: it owns the permission, correcting and deleting | |
| [Teams](https://claude.ai/artifact/LaCPrQ6o6kipdWkuCuRuFt), same lane | Teams becomes one more source line, asked together with mail | |
| Chores | Builds on: its version of Squrell PA comes first | |

**Limits you will notice**

- Days in Today stay India days, whatever time you choose.
- The review sees only chats in the Today workspace.
- It can't tell whether you read a summary, so it won't suggest dropping one for that.
- Undo is asking for the old source back. A history with one-press undo belongs to the later lane.

## 8. Phases

All in vam-marketplace, lane `feat/assistant`.

| | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| OA1 | Your own sources and times | "Add Jira, drop WeTrack" works, with a test first | M | Chores' Squrell PA version |
| OA2 | Your preferences | "Customers first, five lines" is kept and used each morning | S | OA1, and the memory build |
| OA3 | Own schedules and the weekly review | Other scheduled jobs, and at most three suggestions a week | S to M | OA2 |

```mermaid
flowchart LR
  subgraph NOW["Can be built during the trial"]
    A["OA1"] --> B["OA2"] --> C["OA3"]
    MB["Memory build"] --> B
  end
  C --> G{"Ten trial days over?"}
  TR["Today trial"] --> G
  G -->|"yes"| ON["Released, you update Today"]
  ON --> TW["Teams joins the round"]
```

Your trial is safe while we build. Its workspace keeps its version of Squrell PA until you choose the new one.

**Later, tracked:** own skills and playbooks with history and undo, days in other time zones, a review that is silent in quiet weeks, sharing your setup with a colleague.

## 9. Choices, all approved as recommended

1. **By name: is one line and one notice fine in a week with nothing to suggest?** Answer: yes. Full silence needs a VAM change and is tracked for later.
2. **May the assistant ask a new agent once before it adds a source?** Answer: yes. It costs one run, and you see real lines before you decide.
3. **What happens to open items of a source you drop?** Answer: it asks you each time.
4. **When is the review?** Answer: Friday, 16:00. You can change it on the card or later.

Next: the spec for OA1.
