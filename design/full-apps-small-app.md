# A small app on the new core: design

**An agent writes a few short files. You open the app, see its last screen at once, and VAM wakes its machine while you look. This part brings that into VAM for apps with one screen, and it keeps your data when the tables change later.**

29 December 2026. First part of [Full-blown apps in VAM: scope](https://claude.ai/artifact/2ZG6LwBwc7itFdYNzrnwLF), with the goals of [How fast apps open](https://claude.ai/artifact/9x5eDqt3E7pEykvTNBNKRG). Read against VAM main (rc.11, `b13bb8b1`) and Squrell App `feat/app-look` (`c5bfa28`). Code was read, not run. The risky parts were tried in small tests (section 6). Nothing is built. **Updated the same day** with your two decisions: every agent can make apps, and an app is shared with its data but never with the workspace.

**Approved on 29 December 2026 by the coordinator, under Roshan's delegation of 10:59 UTC the same day,** with yes to all five questions in section 9. Roshan can still change them.

## 1. What it solves

Today an app is a page, a list of buttons, a Python program and a data file that must all agree. The first click after a sleep takes 1.6 seconds. This part replaces them with a few files that can't disagree, and starts the machine before you click.

Many screens, own blocks, logic and design files are later parts. They use the same folder and the same core, so nothing here is thrown away.

## 2. How it works

**The whole app, as the agent writes it:**

```text
apps/todo/
├─ app.blocks      the screen
├─ queries.sql     what it shows          -- name: todos :many
├─ actions.sql     what the buttons do    -- name: add (title: text) :free "Added"
├─ tables.sql      the tables, as they are now
├─ sample.sql      made-up data, for tests only
├─ changes/        one file for each later change to the tables
└─ data/app.db     made by VAM, never by the agent
```

**From writing to using:**

```mermaid
flowchart TD
  W["Agent writes the files"] --> T["try_app: tests on a throwaway copy"]
  T --> P["page_publish"]
  P --> C{"VAM checks the names and buttons.<br/>The core, in the machine, checks the SQL"}
  C -->|"a fault"| F["File, name and fix,<br/>back to the agent"] --> W
  C -->|"fine"| V[("Published version:<br/>all files, fixed")]
  V --> O["You open the app"]
  O --> L["Last screen, at once"]
  O --> K["VAM wakes the machine"]
  K --> N["Newest data"]
  L --> B["You press a button"]
  N --> B
  B --> A["The core runs that action,<br/>all of it or nothing"]
  A --> H[("Data history,<br/>as today")]
  A --> S["VAM draws the new screen"]
```

**Who does what**

- **The core** is a small new program in the machine, called `vam-app`. It runs the SQL and gives back data. It has no network and can only reach the app's data folder.
- **VAM** reads the files, checks each press, and draws the page. It still never opens an app's database.
- **The published version is what runs.** VAM hands the core the published files with each request. Today the Python file is taken from the workspace, so an agent's half-finished edit already changes your app. That stops.

**Opening the app:**

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant VAM
  participant M as App's machine
  You->>App: Open To-do
  App->>VAM: Read the page (as today)
  VAM-->>App: Last screen
  App->>VAM: Open (new)
  VAM->>M: Start it if it sleeps
  VAM->>M: Published files, "only look"
  M-->>VAM: Data
  VAM-->>App: The screen with the newest data
  Note over App: Swapped in only if something changed
  loop Every 2 minutes, while the window is in view
    App->>VAM: Stay awake
  end
```

**Pressing a button:**

```mermaid
sequenceDiagram
  participant App as Squrell App
  participant VAM
  participant M as App's machine
  App->>VAM: Press "add" with its values (as today)
  VAM->>VAM: Owner? Known button? Right values?
  VAM->>M: Published files, "add", values
  M->>M: Run the SQL in one step, then the questions
  M->>VAM: Save the data as a new version
  M-->>VAM: Message and data
  VAM-->>App: The new screen
```

**The app's machine:**

```mermaid
stateDiagram-v2
  [*] --> Asleep
  Asleep --> Waking: you open the app, or press
  Waking --> Awake: machine started, core run once
  Awake --> Awake: press, or "stay awake"
  Awake --> Asleep: 5 minutes with neither
  Awake --> WithTheAgent: the agent starts work in this workspace
  WithTheAgent --> Asleep: its work ends
```

While the agent works in the same workspace, your app uses the agent's machine, as today.

## 3. Data

**No new table in VAM.** What is new sits in the files:

| What | Where | Who writes it |
|---|---|---|
| The app's files | The published version | VAM, at publish |
| `page.json`, now made from the files | The published version. The agent never sees or writes it. The rest of VAM keeps reading it, so pins, agents' presses and questions work as today | VAM, at publish |
| How many files of `changes/` were run | A number inside `app.db` | The core |
| "Tables changed" as a cause in the data history | The history that exists | VAM |

**When the tables change.** The agent edits `tables.sql` and adds, for example, `changes/001-due-date.sql`. The number in `app.db` tells the core what is still to do.

```mermaid
flowchart LR
  E["Agent adds a column"] --> Q{"Do the old tables plus the<br/>change file give the new ones?"}
  Q -->|"no"| R["Refused: add a change file"]
  Q -->|"yes"| Z{"Works on a copy<br/>of the real data?"}
  Z -->|"no"| R2["Refused, with the reason.<br/>The old app stays"]
  Z -->|"yes"| G["Published. Runs once on the<br/>real data at the next open"]
```

- A published change file can't be edited or removed.
- **Going back** to older data brings back the old number, so the core runs the missing changes again by itself.

## 4. Interfaces

**One new route**, in place of the two you approved (open a screen, and wake). Opening the screen already needs the machine, so one call does both: `POST /v1/pages/{id}/open`.

| Part | What |
|---|---|
| Who | The owner, with the same sign-in as for a press. App keys are refused |
| Request | `{}` opens the screen. `{"stay": true}` keeps an awake machine awake, and does nothing more |
| Answer | `{"status": "ok", "page": {...}, "coldStart": true, "durationMs": 640}`. For `stay`: 204 |
| Errors | As for a press: 403 `owner_only`, 403 `agent_not_runnable`, 404 `not_an_app`, 422 `app_error`, 429 `rate_limited` or `app_busy`, 503 `node_full`, `machine_unavailable` or `app_data_unavailable`, 504 `handler_timeout` |
| New error | 422 `app_change_failed`: a change to the tables did not work, and the data is as it was |
| Never | Changes data, or writes a press or a version. The one exception is making or changing the tables |

**Inside VAM, between VAM and the machine**, the message that runs a press gets two changes: a mark "only look", so nothing is saved after it, and it may be longer than 64 KB.

**In the files**

| | How it is written |
|---|---|
| A question | `-- name: todos :many`, or `:one` |
| An action | `-- name: done (id: integer) :free "Done"`. The line under it says what it does, for agents |
| Values | `text`, `integer`, `number`, `date`, `boolean`. A default after `=` |
| May an agent press it alone? | `:free` or `:ask`. One of them is required, as today |
| What a table means | Comments in `tables.sql`. Agents read them when they ask the data |

**Agent tools.** No new tool.

| Tool | What changes | Side effects |
|---|---|---|
| `page_publish` | Takes `apps/todo/app.blocks`. Its answer names the file, the question and the fix | As today |
| `try_app` | Works on such a folder. `data` may also be `sample` | None, a throwaway copy |
| `use_app` | Nothing to learn | As today: `:ask` asks you first |

**Every agent can make and use apps.** It is part of VAM, so no agent and no listing needs a setting for it. Today seven of our eight listings can't, because they block every tool that they don't name, even writing a file.

| Every agent gets | Limit |
|---|---|
| `page_publish`, `try_app`, `use_app` and the app guide | Buttons marked `:ask` still ask you |
| Reading and writing files | Only inside `apps/`. Other files follow the agent's own settings |
| Testing without the right to run commands | Only for the new folder, because only the core runs there |

An agent that names one of these tools as blocked stays blocked. As today, background jobs get no `use_app`.

**Narrowed on 29 December 2026 by the spec of FA5** (`spec/features/full-apps/5-every-agent.md`, approved by the coordinator under Roshan's delegation): without a permission of its own, an agent writes only a small app's own files, not all of `apps/` (FA-R124), and runs of shared Apps get nothing of this (FA-R128).

**Your company's own rules for apps.** An admin writes one text, for example "Always show amounts in euros". Every agent gets it together with the guide, each time it makes or changes an app.

- It is one new field, `appRules`, on the route that already holds the company look (`/v1/node/theme`), so there is no new route. The same admins may edit it, on the Look screen of Squrell App. Saving a look from an older app, which doesn't know the field, leaves the text as it is.
- At most 4 KB, plain text. A change counts from an agent's next run.
- It guides agents and is not a lock. It can't give an agent a right or switch off a check.

## 5. Permissions and safety

- Only the owner opens and presses, as today. An agent presses through the same gate.
- **The data folder is locked while looking.** A question that would change data is refused by SQLite and again by the machine.
- **Refused in SQL:** other database files, extensions, and settings of the database.
- An open leaves nothing on a receipt, because it changes nothing. Presses are kept as today.
- **Waking never gets in the way.** It never stops or resumes an agent's work, and it leaves the last 8 of the node's 64 machine places free. A widget on a dashboard doesn't wake its app until you press it.

| Limit | |
|---|---|
| All files of an app | 256 KB |
| Rows of one question | 200. The page then says that there are more |
| Data of one screen | 256 KB, as today |
| Time of a press, of an open | 10 s, 5 s |
| Opens in a minute | 120, counted apart from the 30 presses |

## 6. Failure paths

| Case | What happens |
|---|---|
| The machine doesn't start, or the node is full | You keep the last screen, with "Not up to date". A press tries again |
| The core stops halfway through a press | SQLite undoes the half. The next open repairs the file first |
| A change to the tables fails on real data | Nothing changed. You keep the last screen, presses are refused, and the agent gets the reason |
| VAM can't save after a press | As today: "Not saved", and the next press tries again |
| An app is left open | After 30 minutes without a press it may sleep. It wakes when you come back to the window |
| The agent may no longer be used | The last screen still opens. Opening and pressing are refused |
| The workspace or app is deleted | 404, and the app view says so |
| The node still has an old machine image | Publishing says that the node needs the new image |

**Tried in small tests today**

| Test | Result |
|---|---|
| Old tables plus a change file, compared with the new tables | Equal. A forgotten change file is noticed |
| A change on 20,000 rows, going back, opening again | Applied again, all rows kept |
| A change that fails halfway | Nothing left behind |
| Reading after a crash, without the right to write | SQLite refuses. So an open that finds this asks VAM for one repair with saving on |
| VAM's page check with no rows yet | Opens, and a wrong name still gets "did you mean item.title?" |
| The trial core with the to-do app and about 200 rows, on this computer, without a machine | 20 ms to open, 24 ms for a press |

Not tried: a real machine, and a model writing these files.

## 7. What it changes

| | | |
|---|---|---|
| Presses, approvals, data history, copies | Builds on | Used as they are |
| Agents' permissions: "block what isn't named" | Deviates | It no longer blocks making and using apps. Decided by you on 29 December |
| Company look: route and screen | Extends | One new field for the company's rules. The setting was approved by you on 29 December |
| Page drawing and its check | Builds on | Used as they are |
| 5 minutes until sleep | Extends | "Stay awake" counts as use. It then sleeps 3 to 5 minutes after you close it |
| Data history | Extends | One new cause, "Tables changed" |
| Scope: two new calls | Deviates | One route does both. **Your choice** |
| Scope: the machine sends "blocks and data" | Deviates | It sends only data. The blocks come from the published version, so a machine can't change your page. **Your choice** |
| The message between VAM and the machine | Extends | "Only look", and longer. **Your choice** |
| Speed page: keep the core running in the machine | Deviates | First start it for each request, which is simpler. Section 9, question 4. **Your choice** |
| The new folder as the only format | As approved | Old apps keep working on the lane until its last part, because buttons for connected tools and the Today app still need them. They go before the release |

**Not in this part, with a clear refusal at publish:** `screens/`, `parts/`, `logic/`, `design/`, `look.json`, pages of a long list, buttons for connected tools.

**Ready to live outside a workspace.** You decided to share an app with its data, and never the workspace. So the core gets only two things: the published files and the app's data folder. It never sees chats or other files. Two ties are left for the team apps part to cut: the app still uses its workspace's machine, and VAM stores the published files under that workspace.

**Kept for later parts:** chart values under the mouse, for all apps, come with the design files. Squrell PA's own copy of the guide goes when the guide covers everything in it. Colleagues with the levels look, use and change belong to team apps.

## 8. Phases

| | Outcome | Size | Needs |
|---|---|---|---|
| **FA1 The core** | `vam-app` is in the machine image. It reads the folder, runs questions and actions, and names each mistake | M | |
| **FA2 Publish and press** | An agent publishes a small app, you press its buttons, and the data history works | L | FA1 |
| **FA3 Tables that change** | A new column keeps all data, also after going back | M | FA2 |
| **FA4 Agents test and use it** | `try_app` and `use_app` work on it, with a short guide and a starter app | M | FA2 |
| **FA5 Every agent** | All agents, now and later, can make and use apps with no setting | S | FA4 |
| **FA6 Open and wake** | VAM wakes an app, gives the newest screen, and keeps it awake | M | FA2 |
| **FA7 In Squrell App** | Apps open at once, refresh by themselves, and stay awake while you use them | S | FA6 |
| **FA8 The speed goals** | Measured on your server: 0.1 s to open, 0.5 s for the first click. If missed, fixed before the part is done | M | FA7 |
| **FA9 Company rules** | An admin writes the company's rules for apps, and every agent follows them | S | FA4 |

FA3, FA4 and FA6 can be built side by side. FA9 can come any time after FA4.

## 9. Questions

1. **One route, `open`, in place of two?** Recommended: yes. By name, because it is a new route.
2. **"Only look" and longer messages between VAM and the machine?** Recommended: yes. By name, because it changes a protocol. Nobody outside VAM uses it.
3. **Always run the published version, and take the blocks from it?** Recommended: yes. By name, because the scope drew it differently.
4. **Start the core for each request first, and keep it running only if FA8 misses a goal?** Recommended: yes. By name, because the speed page said to keep it running. FA8 tries in this order: load the core into the ready-made start image, then keep it running, then ready-made machines.
5. **Leave the paid test with a real model until the later parts are there?** Recommended: yes. You approved one test, and it says more with the full format.

One cost to know: an open app now holds the workspace's machine. If you then write to the agent beside it, VAM must first put that machine away. Today this happens only after a press. FA8 measures the delay.

## 10. Approved

Nothing is open on this page. Next is the spec of FA1. Merging to main stays Roshan's word.
