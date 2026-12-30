# Full apps with many screens: design

**An agent writes a real app, such as a CRM: many screens with a menu and Back, its own blocks, logic and design. Squrell App opens each screen on its own, so thousands of records stay fast. This is everything still open in the approved scope, for the one rc.12.**

30 December 2026. Second and last part of [Full-blown apps in VAM: scope](https://claude.ai/artifact/2ZG6LwBwc7itFdYNzrnwLF). It builds on [A small app on the new core](https://claude.ai/artifact/Co8rK9TgURDaqhv2BqhgE4), which is built except its speed test. Read against `feat/full-apps` (VAM `057a1766`, Squrell App `f5763d9`) and the playground. Code was read, not run, except the two tests in section 6.

**Approved on 30 December 2026 by the coordinator, who chose the recommended answers to all five questions for Roshan** under his message of 19:08 UTC the same day. Roshan can still change them.

## 1. What it solves

Today a new app has one screen, no logic of its own and VAM's standard look. This part adds the rest of what you tried in the playground. A one-screen app stays exactly as short as it is.

## 2. How it works

**What is new in the folder:**

```text
apps/harbour/
├─ app.blocks            the frame: Nav([today, people, deals]) and `screen`
├─ screens/people.blocks route people(q: text = "", page: integer = 1) "People"
├─ parts/cards.blocks    own blocks: PersonCard(p) = Card(...)
├─ parts/stage_bar.html  own HTML with holes for the data
├─ queries/  actions/    more than one SQL file, if you like
├─ logic/reports.js      what SQL can't say
├─ design/app.css        its own look, inside the house rules
├─ look.json             its colour: {"colour": "teal"}
└─ tools.json            buttons for connected tools (new, question 3)
```

**From a click to the next screen:**

```mermaid
flowchart TD
  C["You click something"] --> K{"Move or change?"}
  K -->|"move: menu, Open, Back, Find, Next"| P["Squrell App notes the place:<br/>person, id 42"]
  K -->|"change: a button"| A["The core runs the action,<br/>in SQL or JavaScript"]
  P --> O["VAM checks the place<br/>against the route"]
  A --> O
  O --> Q["The core runs only<br/>this screen's questions"]
  Q --> D["VAM puts own blocks in place,<br/>draws, adds the app's design,<br/>checks the page"]
  D --> S["The screen changes"]
```

**Who keeps what**

- **Squrell App keeps where you are,** one trail for each menu entry. So two windows, or two colleagues later, never move each other. VAM and the core remember no place.
- **The core** gives back only data, as before. Which questions a screen needs, it reads from the published files.
- **VAM** puts own blocks in place, fills HTML blocks, draws and checks. The machine still can't change your page.

```mermaid
sequenceDiagram
  participant You
  participant App as Squrell App
  participant VAM
  participant M as App's machine
  You->>App: Open "Mira" in the list
  App->>VAM: Open, at person 42
  VAM->>M: Published files, "only look", person 42
  M-->>VAM: Data of three questions
  VAM-->>App: The new screen
  You->>App: Move the deal to "Won"
  App->>VAM: Press move_deal, from version 7, at deal 9
  VAM->>VAM: Has this button become stricter since version 7?
  VAM->>M: The action, then deal 9 again
  M-->>VAM: Message and data
  VAM-->>App: "Moved to Won", and the screen
  You->>App: Back
  App->>VAM: Open, at person 42
```

```mermaid
stateDiagram-v2
  [*] --> People
  People --> Person: Open (one step)
  Person --> People: Back, at the same place in the list
  People --> People: Find, Next (no step)
  Person --> Deals: menu
  Deals --> Person: menu, Mira is still open
```

## 3. Data

**No new table in VAM, and no new file in the app's data.**

| What | Where | Who writes it |
|---|---|---|
| Screens with their values and titles, tool buttons, the colour | The `page.json` that VAM makes at publish | VAM |
| Where you are | Squrell App's memory, until you close it. Then the app starts at its first screen | Squrell App |
| The saved picture | Always the first screen, so a fast start and widgets work as today | The core, after each press |
| Allowed steps, `-- moves: deal.stage Lead > Offer` | In `tables.sql`. The core puts them on for each press and never stores them, so changing them needs no change file | The agent |

## 4. Interfaces

**No new route.** Two routes that exist get fields:

| Route | New in the request | New in the answer |
|---|---|---|
| `POST /v1/pages/{id}/open` | `at`: `{"screen": "person", "values": {"id": 42}, "menu": "people", "back": true}`. Without it: the first screen | `at`, checked and filled in, with the screen's title |
| `POST /v1/pages/{id}/calls` | The same `at`, and `version`: the version the page was drawn from | `at`: another place if the logic moved you. Or `gone: true` if this record no longer exists |

`menu` and `back` only say which entry to mark and whether to show Back.

| Error | When |
|---|---|
| 400 `input_invalid`, with `field` | An unknown screen or a wrong value. Squrell App then goes to the first screen |
| 422 `app_error`, `appCode` `not_there` | An open of a record that no longer exists. Squrell App goes one step back |
| 400 `input_invalid`, 404 `action_not_found` | The button became stricter, takes other values, or is gone since `version`. Nothing ran. The screen is drawn anew |

**In the files**

| | How it is written |
|---|---|
| Menu | `Nav([today, people], icons: {people: "users"}, counts: {people: data.totals.n})` |
| Move | `Go("Open", person, id: item.id)`, `Back()`, `Pages(data.people)`, and a search as `Form("go_people", ...)` |
| Question | May now use a route value, `:q` or `:id`. New: `-- name: people :page 25` |
| Own block | `PersonCard(p) = Card(...)`. In HTML: `<!-- StageBar(stages) -->`, then the markup |
| Logic | `// name: add_person (name: text) :free "Added"`, then a function. With `:read` it works out data for a screen |
| The SDK | `app.all`, `one`, `run`, `stop`, `go`, `by`, `today`. Nothing else, no network |
| Many rows in one press | A new kind of value: `lines: list(what: text, amount: number)`. SQL reads it with `json_each` |
| Design | Names, columns, own blocks and `class:` are classes. `:opening` plays when a screen opens |

**The page and Squrell App** talk as today. Moves use the message for a press, with the names `go_...` and `back`, which were kept free for this. One new mark, `fresh`, tells the page "this is a new screen": forget typed text, start at the given height, play the opening.

**Agent tools.** No new tool.

| Tool | New |
|---|---|
| `try_app` | Without more words it walks through all screens by their links and names each one that fails or can't be reached. A press may name its screen |
| `use_app` | `read` takes a `screen` with `values`, so an agent can look at one person |
| `page_publish` | Checks every screen, block, function and design file, and names file, line and fix |

## 5. Permissions and safety

- **Moving never changes anything.** It is an open: read only, 120 a minute, not on a receipt.
- **Point 1 of the open list is closed:** an old page can no longer run a button that has since become "ask first", for old and new apps. Not sending `version` skips this check, but then no page was looked at.
- **JavaScript** runs inside the core, behind the machine's locks. It has no files, network or timers, 32 MB, and 1 second. `:read` can't change data.
- **HTML blocks** are filled in VAM, with a limit on steps and size. What comes out goes through the page check, so no scripts, frames or web addresses for pictures.
- **House rules for CSS:** house colours and letter sizes only, no pictures, no `!important`, nothing fixed over the page, motion under 2 seconds and never in a loop. Light, dark, high contrast and the company look keep working, because the house colours come from them.
- **The app's colour** is one of eight names, as you approved for the looks. An admin can switch them off.

| Limit | |
|---|---|
| All files of an app | 256 KB as today, and at most 100 files |
| Screens, own blocks, actions | 40, 60, 64 (actions today 32) |
| Uses of own blocks on one screen, and depth | 300, and 8 inside each other |
| Rows | 200 for each question or page. Logic may read 10,000 |
| CSS | 64 KB together |

## 6. Failure paths

| Case | What happens |
|---|---|
| A new version removed the screen you are on | You land on the first screen, with a short line |
| The record was deleted, by you or an agent | One step back. After your own press its message still shows |
| Logic fails or takes over a second | Nothing is saved. The answer names file and line |
| `:read` logic fails on one screen | That screen says so, the others work |
| The machine sleeps while you read | Your screen stays. The next click wakes it |
| Several menu clicks in a row | Only the last one counts |
| The first screen can't be worked out after a press | The press counts, and the old picture stays |

| Tried today | Result |
|---|---|
| Allowed steps that are put on for each press only | A forbidden step is refused, also from inside an "insert or update". Nothing is left in the file. A row that is replaced as a whole is not caught, so the check refuses `replace` on such a table |
| Rows of a list read in plain SQL | Works |

From the playground: 45 ms for a press on 5,000 people, and JavaScript starts in 0.3 ms. **Not tried:** a real machine, and a model writing such an app. Phase FA8 does both.

## 7. What it changes

| | | |
|---|---|---|
| Open, wake, press, data history | Builds on | |
| Route `open`: one screen of an app | Extends | Approved in the scope |
| Press: `at` and `version` in, `at` and `gone` out | Extends | **Choice 1** |
| Page message: the mark `fresh` | Extends | **Choice 2** |
| App folder: `tools.json`, and lists as values | Extends | **Choice 3.** Not in the scope's folder. Without them agents must still learn the old format |
| Old apps end before the release | Deviates | **Choice 4** |
| `Nav` and `Screen` inside one page | Deviates | Replaced by routes, approved in the scope |
| "The agent picks no CSS" | Deviates | Approved in the scope |
| App colour (phase AL8 of the looks) | Builds on | Built here, as designed there |
| Sharing apps with colleagues | Extends | People who look at the same **screen with the same values** share one answer. That lane must add the place to its key |

**Out, as in the scope:** the drag board, calendar and timeline, `app.call`, `app.ask`, `app.later`, `app.files`, moving old apps over. Also: image files in apps, and a pin of any screen but the first.

## 8. Phases

| | Outcome | Size | Needs |
|---|---|---|---|
| **FA10 Screens** | Routes, menu, moves, questions with values, pages of a long list, allowed steps. A press knows its version | L | |
| **FA11 Logic and lists** | JavaScript actions and `:read`, and values that hold many rows | M | |
| **FA12 Charts** | Values under the mouse, month names, and text that stays readable, on all pages | S | |
| **FA13 Own blocks** | Blocks made of blocks, and HTML with holes | M | FA10 |
| **FA14 Design** | Classes, CSS files, house rules, motion, app colour, print | M | FA12, FA13 |
| **FA15 In Squrell App** | Trails, Back, same place in the list, opening motion, app colour | M | Spec of FA10 |
| **FA16 Agents write them** | `try_app` and `use_app` with screens, tool buttons, the new guide with an example CRM, recipes, Squrell PA without its own copy | M | FA10, FA11, FA13, FA14 |
| **FA8 Proof** | Speed goals and the scenarios on real machines, and a paid test: a model writes the CRM | M | All |

```mermaid
flowchart LR
  FA10["FA10 Screens"] --> FA13["FA13 Own blocks"] --> FA14["FA14 Design"] --> FA16["FA16 Agents"] --> FA8["FA8 Proof"]
  FA11["FA11 Logic"] --> FA16
  FA12["FA12 Charts"] --> FA14
  FA10 -.->|"spec only"| FA15["FA15 Squrell App"] --> FA8
```

**Side by side from the start: FA10, FA11, FA12 and FA15.** FA15 is built against a made-up node, as FA7 was.

FA8 can start on GitHub's machines, which have what our small machines need. Your own server gives the final numbers, before or after the release.

## 9. Questions

1. **May a press say from which version and which screen it comes?** Recommended: yes. By name, because it changes a route. It closes point 1 of the open list, and brings back the right screen.
2. **One new mark in the messages to the page, `fresh`?** Recommended: yes. By name. Without it a new screen keeps old text and height.
3. **`tools.json` for buttons of connected tools, and lists of rows as a value?** Recommended: yes. By name, because the folder was approved without them. Both work as they do in old apps, only written in the new folder.
4. **Stop teaching the old format in rc.12, and remove its code after the release?** Recommended: yes. By name, because the plan was to remove it before. The Today app and hundreds of tests use it, so removing it now costs a lot and brings nobody a feature. Old apps keep working, and agents write only the new kind.
5. **Trying a table change needs room: it works up to about 60 MB of app data. Enough for rc.12?** Recommended: yes. Above that the change is refused, with the reason, and nothing is lost.

## 10. Approved

Nothing is open on this page. The specs follow, FA10 first. Merging to main follows Roshan's message of the same day.
