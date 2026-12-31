# Sharing apps with colleagues: design

**A shared app gets its own place in VAM, with its own machine and data. Everyone reaches it from their own workspace, and VAM checks each person's level at every step.**

**Approved by Roshan on 30 December 2026,** with yes to questions 1 to 5 in section 9.

29 December 2026. Code read on `feat/full-apps` (VAM `b3d8b5ad`, Squrell App `c5bfa28`). Three risky points were tried in small tests, named below. No product code is written.

## 1. What it solves

Your team can open, use and improve one app on one set of data, and nobody gets into your workspace. It carries out the [scope you approved on 29 December](https://claude.ai/artifact/UpqLjYBPzwEMkvwPMkc2Bd).

**Five things here are new since that scope. They are in section 9, and all are approved.**

## 2. How it works

**Where things live.** The app moves out of your workspace once, when you first share it.

```mermaid
flowchart LR
  subgraph YW["Your workspace"]
    YF["App files,<br/>to work on"]
    YC["Your chat and agent"]
  end
  subgraph AW["Asha's workspace"]
    AF["A copy of the app files,<br/>with sample data"]
    AC["Asha's chat and agent"]
  end
  V{"VAM checks:<br/>person, level, button"}
  subgraph P["The app's own place"]
    M["Small machine,<br/>no agent, no internet"]
    D["The real data<br/>and its history"]
    PV["Published versions"]
  end
  YC --> V
  AC --> V
  S["The open app<br/>in Squrell App"] --> V
  YF -->|"publish"| V
  AF -->|"publish"| V
  V --> M
  M --> D
  V --> PV
```

The app's place is a hidden workspace that belongs to VAM. No list shows it, no chat can start in it and no agent works in it. So a press never waits for somebody's agent to finish, as it can in a private app.

**Sharing for the first time**

```mermaid
sequenceDiagram
  participant Owner
  participant VAM
  participant W as Owner's workspace
  participant P as App's own place
  Owner->>VAM: Share with Asha, level "use"
  VAM->>W: Is an agent working here, or waiting for an answer?
  alt yes
    VAM-->>Owner: Refused: "Share it when the agent is done"
  else no
    VAM->>W: Put the app's machine away, save the data
    VAM->>P: Copy the lists of all published versions
    VAM->>VAM: One step on disk: the app, its data and history now belong to the new place, and Asha has "use"
    VAM-->>Owner: Shared
    VAM-->>Asha: Notice: "Omar shared Harbour CRM with you"
  end
```

**Tried in a test on VAM's own code:** data and all versions of its history arrived whole, older versions could still be read, and the next save got the next number. When cut off before the one step, everything was still in the old workspace. After it, everything was in the new one. Deleting the old workspace afterwards lost no data and no published version. The test also showed why VAM must refuse while an agent works there: that agent went on saving into the moved data.

**Pressing, and how others see it**

```mermaid
sequenceDiagram
  participant Asha
  participant VAM
  participant P as App's own place
  participant You as Your open app
  Asha->>VAM: Press "Add customer"
  VAM->>VAM: Asha has "use"? Is the button for approvers only?
  VAM->>P: Wait for a turn, then run it once
  P-->>VAM: Done, data saved as change 42
  VAM-->>Asha: The new screen
  loop every 5 seconds while the app is in view
    You->>VAM: Anything newer than version 8, change 41?
  end
  VAM-->>You: Yes, change 42
  You->>VAM: Show my screen again
  VAM-->>You: The screen. Asked once for all who look at the same one
```

"Anything new?" reads only VAM's own records. It uses no AI and wakes no machine. Text that you are typing stays when the screen is drawn again, as the new app format already plans.

**Changing a shared app**

```mermaid
sequenceDiagram
  participant Asha
  participant AA as Asha's agent
  participant VAM
  participant P as App's own place
  AA->>VAM: use_app, take a copy
  VAM-->>AA: Files of version 7 in a new folder, linked to the app
  AA->>AA: Change it, test it with sample data
  AA->>VAM: page_publish
  VAM->>VAM: Has Asha "change"? Is 7 still the newest?
  VAM-->>Asha: Card: publish for 5 people?
  Asha->>VAM: Yes
  VAM->>P: Try the new version on a copy of the real data
  alt it fits
    VAM->>P: Store version 8, update the tables
    VAM-->>AA: Published
  else a question or table doesn't fit
    VAM-->>AA: Refused, with file and line. Version 7 stays
  end
```

If someone else published version 8 first, the agent takes a new copy into another folder and makes its change there. Nothing is overwritten.

**The states of an app**

```mermaid
stateDiagram-v2
  state "Private, in your workspace" as A
  state "Shared, in its own place" as B
  state "Own place, only the owner" as C
  state "Shared, owner has left" as D
  [*] --> A
  A --> B: first share
  B --> C: stop sharing
  C --> B: share again
  B --> D: owner's account is closed
  D --> B: admin passes it on
  B --> [*]: owner deletes it
  C --> [*]: owner deletes it
```

An app never moves back into a workspace.

**The four answers the scope asked for**

| Question | Answer |
|---|---|
| How do data and history move without loss? | The data doesn't travel. Its history is already kept outside the workspace, under the app's own name. VAM changes in one step whose place it belongs to |
| What does going back a version do when the tables have changed? | VAM makes a **new** version from the old screens, questions and buttons, with **today's** tables. It first checks each question and button against today's data. If one needs a column that is gone, it is refused and named. So data is never changed or lost by going back |
| How long may the line for presses get? | 30 wait at most, each 15 seconds at most. Today it is 4. Reason in section 5 |
| What is a colleague's chat beside a shared app connected to? | Their own agent and workspace: the ones they last used with this app, else their primary agent. The first message carries the app's address. The app's place has no chat |

In the test for going back, seven kinds of table change were tried. One gap is left: a column that must be filled, added later, passes the check, and the old "add" button then fails when pressed. The person sees an error and no data changes.

## 3. Data

All in VAM's own database. VAM alone writes it.

| Table | New field | What for |
|---|---|---|
| `spaces` | `app_place_of`, text | The page id, if this is an app's own place. All lists of workspaces leave it out |
| `pages` | `org_level`, text: `look` or `use` | The level when the whole company has it |
| `page_audience_users` | `level`, text: `look`, `use` or `change` | One level for each named person |
| | `approver`, yes or no | May press "approvers only" buttons |
| `data_sets` | `change_no`, number | Goes up with each saved change. Answers "anything new?" |
| `page_versions` | `published_by`, text | The person. The agent's run is kept already |
| | `made_from`, number | The version it was made from, or gone back to |
| **`app_copies`**, new | `space_id`, `path`, `page_id`, `base_version`, `made_at` | Links a folder in a workspace to the shared app. The owner's old folder gets one too |
| **`app_values`**, new | `call_id`, `page_id`, `values_json`, `created_at` | What people typed. Shared apps only, gone after 90 days |
| **`app_told`**, new | `page_id`, `user_id`, `at` | Who has seen the note that typed values are kept |
| **`app_events`**, new | `page_id`, `user_id`, `kind`, `detail`, `at` | Share, level, owner and go-back events, for the activity list |

## 4. Interfaces

**Routes**

| Route | Request | Answer | Main errors |
|---|---|---|---|
| `PUT /v1/pages/{id}/audience`, exists | For apps: `audience` (`owner`, `users`, `org`), `orgLevel`, `people: [{userId, level, approver}]`. With `org`, people can be named too, for a higher level | As today, plus the levels | 409 `app_in_use`: an agent works in the workspace. 400 `old_format`: the app must be rebuilt first. 400 `level_not_allowed`: change for the whole company |
| `GET /v1/pages?shared=true`, exists | | Apps shared with you: title, owner's name, your level | |
| `GET /v1/pages/{id}`, exists | New: `?since=8.41` (version and change) | 204 if nothing is new. Else `version` and `change` | 404 when you no longer have access |
| `POST /v1/pages/{id}/calls` and `/open`, exist | No change | No change | 403 `level_too_low`, 403 `approvers_only`, 429 `app_busy` |
| `POST /v1/pages/{id}/versions/restore`, **new** | `{"version": 5}` | The new version's number | 409 `does_not_fit`, with the question or button. 403 `level_too_low` |
| `GET /v1/pages/{id}/versions`, exists | | Also who published it, and from which version. Open to "change" | |
| `GET /v1/pages/{id}/activity`, **new** | `?before=`, 50 at a time | Who, person or agent, what, when, the typed values, and refused presses | 403 `owner_only` |
| `PUT /v1/pages/{id}/owner`, **new** | `{"userId": "..."}` | The app with its new owner | 403 `owner_only`. 400 `person_not_active` |

"Anything new?" needs no route of its own, so that route from the scope is dropped. The activity list does need one. The data history that exists thins out over time and doesn't show refused presses.

**Tools.** No new tool.

| Tool | New | Side effect |
|---|---|---|
| `use_app`, list | Also shows apps shared with the person, and their own shared apps, with owner and level | Reads |
| `use_app`, read or ask | Works on those apps, from any of the person's chats | Reads. The chat is then marked "holds other people's words" |
| `use_app`, press | As above | `:free` runs. `:ask` asks the person on a card. "Approvers only" is always refused |
| `use_app` with `copy: true` | Puts the files of the newest version in a new folder `apps/<name>/` | Writes in the person's own workspace |
| `try_app` | For a linked folder, `data: copy` is refused. Sample or empty data only | As today |
| `page_publish` | From a linked folder it publishes to the shared app | Always asks on a card. The card has no "Always allow" |

**In the app's files:** a third mark for a button in `actions.sql`, `:approvers`, beside `:free` and `:ask`.

**Notice:** `app.shared`, to each newly named person. Sharing with the whole company sends none.

**Squrell App**

| Screen | What it gets |
|---|---|
| Share window | People with a level, approvers, whole company. It says: "Look lets a person's agent ask about all data in this app" and "Change is full trust" |
| Sidebar and dashboard | "Shared with you", and pins that work for shared apps |
| The open app | Refreshes itself, shows a one-time note that typed values are kept, and only offers what your level allows |
| The app's menu | Versions with "Go back", Activity, Pass on. Each only for those who may |

## 5. Permissions and safety

| | Look | Use | Change | Owner | Admin |
|---|---|---|---|---|---|
| Open, ask about all the data | yes | yes | yes | yes | no |
| Press | no | yes | yes | yes | no |
| Press "approvers only" | no | if picked | if picked | yes | no |
| Copy the files, publish, go back a version | no | no | yes | yes | no |
| Share, see activity, delete, go back in data | no | no | no | yes | no |
| Pass on | no | no | no | yes | yes |

- **Checked each time.** VAM reads the level at every step, and again when a press gets its turn. Remove a person, and their next click is refused.
- **An agent has the level of its person, never more.** Background jobs and outside programs with their own key get no shared apps, as today.
- **A person without access gets "not found"**, so nobody learns that an app exists.
- **Change is full trust.** That person can also remove the "approvers only" mark by publishing. The activity list shows who published.
- **What the machine gets:** the published files of one request and the app's data. No secrets, no internet, nobody's files.
- **Typed values:** VAM replaces the presser's own secrets, long company keys typed whole (not for the app's owner), and text that looks like a key, with "[secret]". It can't recognise an ordinary password typed into a normal field.
- **Receipt:** an agent's press or publish is on its run's receipt, as today, with the app and its owner. The typed values are not.

**Limits**

| What | Limit | Why |
|---|---|---|
| Named people | 50, as today | |
| Presses | 30 a minute for each person, as today | |
| Line for presses | 30 waiting, of which 4 from one person. 15 s at most | See below |
| Shared apps awake at once | Up to 56 on a node, together with all other machines | The node has 64 places, and 8 stay free for presses |

**The line, in a simulation.** It counts 0.3 to 0.6 seconds for a press. We measured 0.38 on your Mac.

| | Refused with today's line of 4 | Refused with 30 |
|---|---|---|
| 50 people, each pressing once a minute | 0.05% | 0% |
| 50 people, each pressing every 30 s | 2.6% | 0%, the slowest wait about 4 s |
| 25 people in the same second | 74% | 0%, the slowest wait about 11 s |
| 50 people in the same second | 87% | 35% |

These are calculated numbers. The last phase measures them on a real node before we promise anything.

## 6. Failure paths

| What happens | Result |
|---|---|
| VAM stops during the first share | The app is whole in one of the two places. Left-over copies are cleaned up. Press Share again |
| VAM or the machine stops during a press | As today: the press counts only once its data is saved. The app tells the person if it isn't sure |
| The line is full | "The app is busy, try again", and nothing changed |
| The agent that built the app is gone | Nothing changes for the app. It needs no agent |
| The owner deletes the old workspace | The app stays. Only unpublished edits in that workspace are lost, and the delete window says so |
| Old saves of the workspace still hold data from before the first share | VAM notes them at the move, and clears them when the owner deletes the app's data |
| A colleague's workspace is deleted | Only their copy of the files is lost |
| The owner's account is closed | Colleagues go on. Sharing and deleting wait until an admin passes the app on |
| Access ends while an agent works on a change | Its publish is refused. The files stay in that person's workspace |
| Two people publish at once | The first wins. The second is refused and starts from the new version |
| The node is restored from a copy made before the first share | The app is private again, in its old workspace, with the data of that copy |

## 7. What it changes in existing designs

| Existing design | Effect | |
|---|---|---|
| Share links | **Extends** with levels | Approved in scope |
| App data history | **Builds on.** Its history file isn't touched | |
| Copies to your own storage | **Extends:** the app's own place is copied and restored too | |
| New app format | **Extends** with one more mark for buttons | Approved in scope |
| Only the owner opens and presses | **Deviates** | Approved in scope |
| An app needs its workspace and agent | **Deviates,** for shared apps | Approved in scope |
| Publishing doesn't ask | **Deviates,** for shared apps | Approved in scope |
| Pages close when the owner leaves | **Deviates,** for shared apps | Approved in scope |
| At most 4 presses wait | **Deviates,** for shared apps: 30 | Approved, 9.1 |
| Each open runs by itself | **Deviates,** for shared apps: people on the same screen share one answer | Approved, 9.2 |

## 8. Phases

| | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| 1 | The app's own place | An app moves without loss, and works there for its owner | L | New app format: publish, press, open |
| 2 | Levels | Colleagues open and press. "Shared with you", the notice, "anything new?" | L | 1 |
| 3 | Sharing in Squrell App | Share window, list, pins, an open app that refreshes itself | M | 2, new format in Squrell App |
| 4 | Your agent uses shared apps | Ask and press from any of your chats | M | 2, agent tools of the new format |
| 5 | Change a shared app | Copy, publish back with a card, go back a version | L | 4, table changes of the new format |
| 6 | Approvers and activity | Approvers-only buttons, typed values, the activity list | M | 2 |
| 7 | Owners | Pass an app on, by the owner or an admin | S | 2 |
| 8 | The rest of Squrell App | Versions, activity, approvers, pass on, the chat beside a shared app | M | 5, 6, 7 |
| 9 | Proof before release | Many people at once on a real node, and a real copy and restore on S3 or R2 | S | 1 to 8, a small test bucket from you |

## 9. Questions

**These five were not on the approved scope. All were approved by name, as recommended.**

1. **May 30 presses wait in a shared app, in place of 4?** Recommended: yes. With 4, three of four people are refused when 25 press together.
2. **May people who look at the same screen share one answer from the machine?** Recommended: yes. After a press, every open app refreshes. Without this, 50 open apps mean 50 requests for the same screen. It is safe because a screen is the same for everyone.
3. **May a button save who pressed it?** Recommended: yes. A button could use the value `:person`, which VAM fills in with the name, so nobody can fake it. Without it, "Approved by" is a field that anyone can type into. It works in buttons only, so screens stay the same for everyone.
4. **One more message inside VAM, which puts an app's files into the machine of a running agent?** Recommended: yes. "Take a copy" needs it, because today VAM can hand an agent only up to 64 KB at a time, into a folder for tool results. It is not a public route.
5. **When an admin closes an account, may the answer list the shared apps of that person?** Recommended: yes, one more field on a route that exists. Else the admin doesn't know that there is something to pass on.

**A smaller point, where I take the recommendation unless you object:**

6. **What does the old owner keep after passing an app on?** Recommended: "change". The new owner can remove it.

## 10. Approval

Roshan approved this design and questions 1 to 5 on 30 December 2026, 09:27 IST. Next: the spec of phase 1.
