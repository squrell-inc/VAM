# Components and light loading: design

Agents get 17 new pieces to build with, pop-ups open where you can see them, and each widget loads only the style it uses. The agent still writes no script.

27 December 2026. Part 1 of the approved scope [Better looking apps](https://claude.ai/artifact/1q87U3jYZpKvdLG9551HC7). Themes get their own design. Read against `feat/app-home` (VAM `6df4ac83`, Squrell App `f593aee`). 

**Approved by Roshan, 27 December 2026, 11:16 AM IST**, with yes to both choices in part 9.

## 1. What it solves

Agents can't make a side menu, a board or a pop-up form, so big apps become one long page. Every widget also carries the whole style file. You can try the pieces in the [working sample](https://claude.ai/artifact/BEXfmpeDg1JxPArsJuxB3c).

**Testing also turned up three faults in today's apps, and this design fixes them:**

| Fault today | Fix |
|---|---|
| **"Are you sure?" can open out of sight.** The app's frame is as tall as its content, and the question opens in the middle of it. In my test it opened about 1,300 pixels below the visible part | The app fills the space it has and scrolls inside it |
| **An app can stop opening when its data grows.** VAM refuses a page over 5,000 parts. A table row with a button uses 12, so about 400 rows is the end | A higher limit, and VAM shows fewer rows instead of refusing |
| **Delete, Cancel and Save all look the same.** The company colour is locked by default, and the lock paints every button | The lock covers only the main button |

## 2. How it works

```mermaid
flowchart TD
  A["Agent writes page.blocks:<br/>pieces and data"] --> C{"VAM checks it"}
  C -->|"wrong piece or place"| F["Reason and fix,<br/>back to the agent"] --> A
  C -->|"fine"| S["Published"]
  S --> O["You open it"]
  O --> D["VAM draws it with today's data"]
  D --> L{"Too many rows<br/>for one page?"}
  L -->|"yes"| T["Shorter lists,<br/>'and 40 more'"] --> P
  L -->|"no"| P["Adds the style of the pieces<br/>in the file, and packs it small"]
  P --> W{"Where does it show?"}
  W -->|"app view"| V["Fills the view. Menu, pop-ups,<br/>launch animation"]
  W -->|"widget"| G["First screen only.<br/>No menu, no pop-ups"]
```

**When you press something in a pop-up:**

```mermaid
sequenceDiagram
  participant You
  participant Frame as App in its frame
  participant App as Squrell App
  participant VAM
  You->>Frame: Press New request
  Frame-->>You: The pop-up opens, no trip to VAM
  App->>Frame: New data arrives meanwhile
  Note over Frame: It waits, so your typing stays
  You->>Frame: Press Send
  Frame->>App: Action and values, as today
  App->>VAM: Runs the action
  alt It worked
    VAM-->>App: The new page
    App->>Frame: Swap it in
    Frame-->>You: Pop-up closes, the changed row glows once
  else It failed
    VAM-->>App: The reason
    App->>Frame: The reason
    Frame-->>You: Pop-up stays open with your text
  end
```

## 3. The pieces

This is the whole file for an app with a menu, a filter, a side panel and a pop-up form:

```
root = Page("Client projects", [Nav([home, requests])])
home = Screen("Overview", [Stat("Active", data.active, trend: data.weeks, trendBy: "active")], icon: "home")
requests = Screen("Requests", [new, list], icon: "inbox", count: data.open)
new = Dialog("New request", [Form("add", [Input("what", "What do you need")], submit: "Send")], icon: "plus")
list = Filter("status", [Table(data.requests, [Col("Request", item.what), Col("Status", Badge(item.status))],
  detail: Detail(item.what, [KeyValue("Asked by", item.who), Button("Approve", "approve", values: {id: item.id})]))])
```

| Piece | How the agent writes it | Rule |
|---|---|---|
| **Nav**, **Screen** | `Nav([Screen(name, [...]; icon, count)])` | 2 to 8 screens. The guide says tabs for up to 4, a menu from 5 |
| **Card** | `Card([...]; title, subtitle, icon)` | |
| **Icon** | `Icon(name; tone, size)` | About 60 names, from the set the Squrell App already uses |
| **Avatar** | `Avatar(name; label)` | Initials. No photos yet |
| **Banner** | `Banner(text; title, tone, icon)` | |
| **Filter** | `Filter(field, [...]; options)` | Up to 8 values, plus All |
| **Detail** | `detail: Detail(title, [...])` | On a Table, List, Board or Calendar |
| **Menu** | `Menu([Button or Link]; label)` | Up to 8 items |
| **Dialog** | `Dialog(title, [...]; label, icon)` | Not inside another pop-up |
| **Split** | `Split([main], [side])` | Side goes below when narrow |
| **Timeline** | `Timeline(rows, text; time, icon, tone, limit)` | |
| **Steps** | `Steps([names], current)` | 2 to 8 steps |
| **Markdown** | `Markdown(data.notes)` | Headings, lists, bold, links, tables. No pictures or HTML |
| **Board** | `Board(rows, field, card; columns, detail, limit)` | Up to 8 columns. A card moves by its menu |
| **Calendar** | `Calendar(rows, date, title; tone, detail)` | Last, this and next month |
| **Choice** | `Choice(name, label, options; many)` | A form field |

**New options on old pieces:** `trend` on Stat, `icon` and `quiet` on Button, `count` on Tab, `cols` on List, `detail` on Table and List. An empty Table or List gets a friendly drawing.

**In a widget**, an app shows its first screen without the menu, side panels or pop-ups. Existing Tabs keep working there. Dashboard cards can't use Nav, Dialog, Menu or Detail at all: they only show things, and a press opens them.

## 4. How it stays light

Measured in Chromium. The Mac app is not measured.

| | Today | After |
|---|---|---|
| **One number widget, sent to you** | 12 KB | About 3 KB, packed to 1 KB |
| **Style inside it** | All 11 KB | About 3 KB |
| **Company font** | Never loads | One download, about 35 KB, shared by all widgets |
| **20 widgets, time to show** | 0.15 s | 0.20 s with the font |
| **20 widgets, memory** | 43 MB | 52 MB with the font |

- **The style follows the pieces in the file, not what shows today.** If it changed with the data, the Squrell App would rebuild the whole app after a press, and you would lose your place.
- **The font costs a little.** Each widget keeps its own copy in memory. The italic file loads only when a page has italic text.
- Tests check the sizes: a small widget's style stays under 8 KB, and the whole style file under 24 KB.

## 5. Motion

- **The launch plays once for each app**, until you close or reload the Squrell App. Not in widgets.
- **It needs no message.** The Squrell App marks the page when it builds it, and our script takes the mark off. So the new message you approved is left to light and dark, in the themes design.
- **A row glows when its text changed.** If more than five rows changed at once, none glow.
- No motion in print, or when your device asks for none.

## 6. Data and interfaces

**No new tables, routes, permissions or tools.**

| What | Change |
|---|---|
| `blocks/1` | The pieces and options above. Nothing old is removed or renamed |
| `GET /v1/pages/{id}` and the answer to a press | Same fields. Packed with gzip when the app asks for it |
| The page the Squrell App builds | Two marks on it: "in a widget" and "first open" |
| Our fixed script | Remove the launch mark, glow, hold new data while a pop-up is open, send several picks from Choice (one per line) |
| Agents' guide | A new page, `pieces.md`. The main guide has 4 KB left, too little for all this |

## 7. Safety and failures

- The frame, its rules and the check before each action stay as they are. Pop-ups and menus are plain browser features.
- Markdown is turned into safe pieces by VAM. Links must be `https` or `mailto`.
- What goes on the receipt does not change.

| What happens | What you see |
|---|---|
| **Too many rows** | Shorter lists with "and 40 more". The agent gets a warning when it publishes |
| **An icon name doesn't exist** | The agent gets the closest names. From live data, no icon shows |
| **An older VAM** | It refuses an app that uses the new pieces, and names them |
| **An older Squrell App** | The pieces show, but pop-ups may open out of sight. So the app is released first |
| **An older Mac browser engine** | A menu opens in the middle, not beside its button |
| **The font can't load** | The computer's own font, as today |

## 8. What it changes in existing designs

| Existing rule | |
|---|---|
| Blocks adds, never removes (BK-R74) | **Builds on** |
| The body swaps in place after a press (PL-R32) | **Builds on** |
| Tighter look under 300 pixels | **Builds on**, from App home |
| An app's frame grows with its content | **Changes.** The app fills its view. Documents, decks and chat cards stay |
| About 800 rows, with a message when over (scope) | **Softer.** A warning and shorter lists, not a refusal |
| At most 5,000 parts on a page | **Deviates.** Approved, choice 1 |
| The locked company colour paints every button | **Deviates.** Approved, choice 2 |

## 9. Questions, all answered yes

1. **Your choice: raise the limit from 5,000 to 15,000 parts, only for pages VAM draws from Blocks?** Without it, the 800 rows you approved can't fit. A test page of 800 rows showed in 0.14 seconds, and 0.54 on a computer four times slower. Rows with a side panel use more, so fewer fit. Recommended: **yes**.
2. **Your choice: let the locked company colour cover only the main button?** Then Delete can be red and Cancel grey. Recommended: **yes**.
3. **Launch animation once for each app, until the Squrell App is reloaded?** Recommended: **yes**.

## 10. Phases

| | Phase | Outcome | Size | Depends on |
|---|---|---|---|---|
| **AL1** | Light and steady base | Small style, packed answers, the font, apps that fill their view, and the three faults fixed | M | App home |
| **AL2** | Look and layout | The new look, Nav, Screen, Card, Icon, Avatar, Banner, the new options, hover and launch | M | AL1 |
| **AL3** | Filter and pop-ups | Filter, Detail, Menu, Dialog | M | AL2 |
| **AL4** | The next seven | Split, Timeline, Steps, Markdown, Board, Calendar, Choice, and the row glow | M | AL3 |
| **AL5** | Agents use them well | Three recipes, Squrell PA's guide, and a paid test. You see its price first | S | AL4 |

Each phase adds its own pieces to the guide. The themes design can start now, and its admin screen can be built beside AL2.

**Checked by hand before the release:** pop-ups, menus and memory in the Mac app and on a real phone.

## 11. Next

The spec for AL1.
