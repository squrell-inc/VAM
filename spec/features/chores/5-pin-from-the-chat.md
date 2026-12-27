---
feature: chores
code: CH (CH5 uses CH-R500 to CH-R599)
lane: feat/chores
phase: CH5 (size S)
title: Pin and unpin an app from the chat
status: approved   # CH-R500 to R525 verified 2026-12-27; CH-R530 waits for CH3's listing
approved_by: the coordinator, under Roshan's overnight instruction of 2026-12-26 19:16Z and 19:20Z, with the sidebar when no place is named (CH-R503), Undo while nothing changed since (CH-R522), pinning also when other people's words are in the chat, and the merge of feat/app-home before the build. Roshan has not read it yet.
approved_at: 2026-12-26T23:06:59Z
open_to_change_by_roshan:
  - pinning also when a colleague's or a suspicious text is in the chat ("Beyond the design", 3)
  - the new `source` `pin` of the event `outbox.card` ("The event")
owner_page: https://claude.ai/artifact/MurePrmjuorjkaTW4rcxpX
design: design/chores.md (approved by Roshan, 2026-12-26), sections 2 to 6 and 8; https://claude.ai/artifact/THnmJ3Z5mxdKvnCxTBuCu9
depends_on_specs:
  - spec/features/chores/2-secrets-and-accounts.md (CH1), its check of who may do chores (CH-R100, CH-R101) and the receipt's list `changes` (CH-R150)
  - Squrell-App feat/app-home spec/features/app-home/4-named-dashboards.md (AH4), the pins, places and store function
tracker: .cursor/workstreams/chores.md
repos:
  - VAM               # vam-runtime, vam-spec, vam-orchestrator, vam-cli, e2e/, docs/
  - Squrell-App       # the line in the chat, with Undo
  - vam-marketplace   # one rule and one sentence for Squrell PA, last
new_routes: []
changed_routes: []
new_tools:
  - "`pin_app` (approved in the design, section 4)"
locked_decisions_relied_on:
  - Pin and unpin need no confirmation, and can be undone in the chat (scope, and design section 2).
  - The agent's published rules must name the tool, and it must be the person's chosen assistant (design section 9, question 3).
  - App home owns pins, places and dashboards. `pin_app` and the app's routes use one store function (design section 3, AH-R408).
  - Ten pin changes for each run (design section 5).
  - One app has one pin, on one dashboard, in the sidebar, or both (App home design, section 3).
---

# CH5: Pin and unpin an app from the chat

Read against VAM `feat/chores` `c75c3a54` and `feat/app-home` `6df4ac83`, and Squrell-App `feat/app-home` `b6c765e`. Nothing was run.
Paths are in `crates/vam-orchestrator/src/` or, for the app, `src/`, unless they say otherwise.

| Word | Meaning |
|---|---|
| App | A page of kind `app` that belongs to the person, in any of their workspaces |
| Place | The sidebar, the main dashboard ("Main"), or a dashboard the person named |
| Change | A call after which the app's pin is not where it was |
| Line | What the chat shows for one change, such as "Pinned Sales to the sidebar" |

## Intent

You say "put the Sales app in my sidebar" and your assistant does it at once. The chat shows what changed, with Undo.

## Out of scope

- Cards, documents, decks and the Inbox. Making, renaming or deleting a dashboard. The order and size of widgets.
- Other agents than the chosen assistant, also in the chat beside their own app.
- A list of a person's apps for the assistant. It names an app, and gets candidates when the name isn't clear (CH-R502).
- Changes to App home's screens, routes or tables.

## The settled shapes

**The call.** `{ "app": "Sales", "action": "pin", "place": "sidebar" }`. `app` is a title or a page id. `action` is `pin` or `unpin`. `place` is `sidebar` or a dashboard's name, and may be left out. Any other field is refused.

**What a call does.** Only the named place changes. An app is on one dashboard at most, so another dashboard means a move.

| Call | Result |
|---|---|
| `pin`, `sidebar` | It is in the sidebar. Its dashboard stays |
| `pin`, a dashboard's name | It is on that dashboard, and leaves another one. The sidebar stays |
| `pin`, no place | As `sidebar` |
| `unpin`, no place | It leaves every place |
| `unpin`, one place | It leaves that place. If it was the last one, it is unpinned |

**The answer.** `{"outcome": "changed", "app": "Sales", "before": {"dashboard": "Main", "sidebar": false}, "after": {"dashboard": "Main", "sidebar": true}}`. `dashboard` is a name or `null`. Not pinned is `null` in place of the object. `outcome` is `unchanged` when the app is already so, and then `before` and `after` are equal.

**Refusals**, after `pin_app: `. Nothing changes and no line is shown.

| Case | Text |
|---|---|
| A run that no person started, or an App's run | "A person must be in the chat." |
| The rest of CH-R501 | "Only the person's own assistant can pin apps." |
| No app has this title or id | "The person has no app with this name." |
| The page is a card, a document or a deck | "Only apps can be pinned from the chat. The person can use Pin on it." |
| More than one app has this title | "More than one app has this name. Use the id:", and up to 10 with title, id and workspace name |
| No such dashboard | "There is no dashboard with this name. There are:", and the names, Main first |
| The limit | "10 pin changes are the most for one task. The person can use Pin in the app." |
| VAM can't read or save | "VAM could not save this. Nothing was changed." |

**The event.** The line comes from the run's `outbox.card` event, as a published page's card does (`page_publish.rs`, `append_page_card`), with a new `source`. Nothing in it is written by the agent for this call.

```json
{ "source": "pin", "callId": "call_7", "pageId": "pg_…", "title": "Sales",
  "before": null,
  "after": { "dashboardId": null, "dashboardName": null, "sidebar": true, "position": 4, "sidebarPosition": 2, "cols": 2, "rows": 1 } }
```

`before` and `after` have the same fields. `before` is `null` when the app was not pinned, `after` when it no longer is, and `sidebarPosition` is `null` outside the sidebar.

## Requirements

VAM units are in `vam-orchestrator` unless marked **run** (`vam-runtime`), **spec** (`vam-spec`) or **cli** (`vam-cli`). App scenarios are in `e2e/pin-from-chat.spec.ts` of Squrell-App, and app units are marked **app**.

### The tool in VAM

**CH-R500** WHEN a run starts THE SYSTEM SHALL offer `pin_app` only if the check of CH-R100 holds with `builtin:pin_app` as the named tool: a rule for exactly this tool with `allow` in the released version, a run the person started themselves, not in an App or with an App key, and their chosen assistant. CH1's code does the check for both tools. As with `read_threads` (`session.rs`, `gate_read_threads`), a run that may not use it SHALL have no catalog row. A company's rule that asks or denies still counts. A skill SHALL not use the adapter `pin_app` under another name, nor give a tool of its own this name, also in a run that isn't offered it (as `use_app` in `merge_tool_catalog`).
Proves: `only-the-chosen-assistant-with-the-rule-may-pin`; units `pin_app_needs_its_own_rule`, `a_skill_tool_named_pin_app_is_refused`, (spec) `the_pin_app_adapter_is_reserved`. Status: met

**CH-R501** WHEN the tool is called THE SYSTEM SHALL check all of CH-R500 again from its own records, as CH-R101 does, and take the person from the run bound to the session, never from the call. If something can't be read it SHALL refuse.
Proves: unit `a_pin_needs_a_person_and_their_assistant` (schedule, another agent, App, changed pick, unreadable run). Status: met

**CH-R502** WHEN `app` is given THE SYSTEM SHALL look for it in every workspace of the person: first by page id among all their pages, then by the whole title among their apps, capital letters and spaces at the ends aside. Only when no app has the title does it look at their other pages, to say that only apps can be pinned. It SHALL never guess from a part of a title. When several have the title it SHALL change nothing and list them. An app of somebody else, also one shared with the person, SHALL get the same answer as one that does not exist. Titles and names in an answer are data: one line each, without control characters, cut at 120.
Proves: `an-app-of-another-workspace-is-pinned-by-its-title`; `an-unclear-pin-changes-nothing`; units `someone_elses_app_is_not_found`, `each_refusal_has_its_text` (every row of the refusals, and an unknown field). Status: met

**CH-R503** WHEN the call is valid THE SYSTEM SHALL do what the table "What a call does" says, with the rules of `place_page` (`pins.rs`, AH-R408) and no approval card. A dashboard is found by `dashboard_by_name`, and `sidebar` in any capitals is the sidebar. A new pin has the app's own size, and stands at the end of its place.
Proves: `the-assistant-pins-an-app-without-asking`; `the-assistant-moves-and-unpins-an-app`; unit `each_call_changes_only_its_place` (every row of the table). Status: met

**CH-R504** WHEN the app already is where the call wants it, or is not in the place it should leave, THE SYSTEM SHALL answer `unchanged` with where it is, write no event, and not count the call against the limit.
Proves: `the-assistant-moves-and-unpins-an-app`; unit `nothing_to_change_writes_nothing`. Status: met

**CH-R505** WHEN a change is made THE SYSTEM SHALL save it and its event in one transaction, so there is no change without a line to undo it, and publish the event to open chats after that. `place_page` commits by itself today, so `pins.rs` gets a second entry that shares its inner part (`place_page_in`). WHEN a call that made a change comes again with the same call id in the same run THE SYSTEM SHALL give its first answer and change nothing, so a run that goes on after a restart can't take back a person's Undo. A call that was `unchanged` left nothing to repeat and is looked at anew.
Proves: units `a_change_without_its_event_is_not_saved`, `a_repeated_call_changes_nothing`. Status: met

**CH-R506** WHILE a run has made 10 changes THE SYSTEM SHALL refuse a further one. The count is of the run's own pin events, read in the transaction of CH-R505, so neither a restart nor two calls at once get past it. A person's Undo does not give one back.
Proves: unit `the_eleventh_change_is_refused` (also two at once, and after a restart). Status: met

**CH-R507** WHEN a run with pin changes gets its receipt THE SYSTEM SHALL list each under `changes`, beside the chores of CH-R150, with three fields: `change` is `PIN_APP` or `UNPIN_APP`, `target` is the page id, and `result` is `applied`. It SHALL give no dashboard name, because dashboards are private (AH-R409), and nobody as the one who decided. A run with none has no such line, so other receipts keep their digest.
Proves: `the-assistant-pins-an-app-without-asking`; unit `a_receipt_names_a_pin_but_no_dashboard`. Status: met

**CH-R508** WHEN the tool is offered THE SYSTEM SHALL describe it in at most 600 characters: what it does, the places, that a place left out means the sidebar for `pin` and everywhere for `unpin`, and to call it only when the person asks for it. `vam run` SHALL print a line for a pin event. The docs SHALL name the tool (`docs/src/content/docs/orchestrator/change-proposals.md`) and the event's new `source` (`docs/src/content/docs/telemetry/event-catalog.md`).
Proves: units (run) `pin_app_schema_and_description`, (cli) `a_pin_event_prints_a_line`. Docs: Unproven (read in review). Status: met

### The line in Squrell App

**CH-R520** WHEN a pin event is in a run THE SYSTEM SHALL show its line where it happened in the chat, live and after a reload, as page cards are (`utils/outbox.ts`, `pageCardEvents`), for the same 20 newest finished runs. A repeated event is one line, and one that is not well formed shows nothing. The words come from `before` and `after`:

| Change | Line |
|---|---|
| Into the sidebar, also when it stays on a dashboard | "Pinned Sales to the sidebar" |
| Onto a dashboard, from none | "Pinned Sales to Finance" |
| From one dashboard to another | "Moved Sales from Main to Finance" |
| Out of one place, still in the other | "Removed Sales from the sidebar", or "from Finance" |
| Out of its last place | "Unpinned Sales" |

Proves: `a-pin-from-the-chat-shows-a-line-with-undo` (live, and again after a reload); units (app) `each change has its words`, `a malformed pin event shows nothing`. Status: met

**CH-R521** WHEN a pin event arrives live THE SYSTEM SHALL read the pins again at once, so the sidebar, an open dashboard and the Pin buttons show it, through the same listeners as a change in the window (`onPinsChanged`, `services/pins.ts`). Events read from a finished run SHALL not do that.
Proves: `a-pin-from-the-chat-shows-a-line-with-undo` (the app is in the sidebar without a reload); unit (app) `an old pin event reads nothing`. Status: met

**CH-R522** WHILE an app stands as its line says THE SYSTEM SHALL offer "Undo" on the newest line for that app in the chat, with no time limit. It compares the dashboard and the sidebar with `after`, not the order. An older line for the same app, or one whose app has moved since, SHALL have no Undo. Before the pins are read there is none.
Proves: `undo-is-only-offered-while-nothing-changed-since`; unit (app) `only the newest line of an app has undo`. Status: met

**CH-R523** WHEN "Undo" is pressed THE SYSTEM SHALL read the pins first. If the app no longer stands as in `after`, it SHALL change nothing and say "This was changed since, so nothing was undone." Else it SHALL put the app back as in `before`, with the routes of AH4 and no new one:

| `before` and `after` | What it sends |
|---|---|
| Not pinned before | `DELETE /v1/pins/{id}` |
| Not pinned after | `POST /v1/pins` with the page, places, place numbers and size of `before`. The pin gets a new id |
| Pinned in both | `PATCH /v1/pins/{id}` with the places of `before`. If it came back to a place it had left, `PUT /v1/pins/order` puts it back in the order there |

`PATCH` takes no place number, and the numbers have gaps. So for the order the app reads the pins after the `PATCH`, takes all of them (for the sidebar, all in the sidebar, with `list: "sidebar"`), and puts this one before the first whose number is at least the old one, or last.

Then the line says "Undone" in place of the button until the chat is closed. No second message with an Undo of its own appears. If only the order fails, the app stays at the end, with no error (AH-R421).
Proves: `a-pin-from-the-chat-shows-a-line-with-undo`; `undoing-an-unpin-puts-the-app-back-where-it-was`; `undoing-a-move-puts-the-app-back-in-its-order`; unit (app) `a change since then is not undone`. Status: met

**CH-R524** WHEN Undo is refused THE SYSTEM SHALL say why under the line: for 404 "This can't be put back, because it or its dashboard is gone.", and else "This couldn't be put back:" and the reason, and then the button stays. A second press while one is under way SHALL do nothing.
Proves: `undoing-an-unpin-puts-the-app-back-where-it-was` (also with the dashboard deleted); unit (app) `one press is one undo`. Status: met

**CH-R525** WHILE the line is shown THE SYSTEM SHALL let Undo be used with the keyboard and by touch, name the app in its label ("Undo: Pinned Sales to the sidebar"), read a new line and "Undone" out, and never cut the line on a narrow screen. It works the same in the desktop app, which already lets these routes through (AH-R423).
Proves: `a-pin-from-the-chat-shows-a-line-with-undo` (keyboard, phone width, the label and the `status` role); the desktop app by hand. Status: met

### Squrell PA

**CH-R530** WHEN Squrell PA is published with this phase THE SYSTEM SHALL have the rule `{ "target": "builtin:pin_app", "decision": "allow" }` in its agent file, and one sentence in its instructions, as an exception to "ask the member before you take any action that changes something": when the member asks to pin, move or unpin an app, use `pin_app` at once. It SHALL merge only after CH3's listing change, and after every node runs this phase and the app is updated. Its version is the next free one.
Proves: `tests/squrell-pa/listing.test.ts` in vam-marketplace (changed). That a real model calls the tool well: Unproven (a paid test, by Roshan's word). Status: pending

## Older versions

- **An older app** draws nothing for the event, because it has no `jig` it knows (`outboxFromEvent`). The assistant's words still say what was done, and Pin in the app can change it.
- **An older node** has no such tool. Its assistant can't pin, so the listing goes last (CH-R530).

## Not proven by these tests

By hand on a real node before the release: Squrell PA pins an app of another agent's workspace, and Undo on a phone and in the Mac app.

## Delivery

- **How the lane gets AH4.** `feat/app-home` is merged into `feat/chores` in VAM and in Squrell-App before wave 1, as a plain merge. A trial merge of the four heads above has no conflicts. If App home is on `main` by then, `main` is merged instead. After such a merge Chores can't be released before App home, only with it or after it. Later fixes on `feat/app-home` are merged again.
- **After CH1.** The check of CH-R100 and the list of CH-R150 must be on the lane first. CH2, CH3 and CH4 are not needed for the build.
- **Waves:** 1, VAM (R500 to R508). 2, Squrell App (R520 to R525). 3, the listing (R530), held as it says.
- VAM scenarios are in the process lane with the mock model. No CI on the lane; each wave runs its tests in the thread.

## Beyond the design

1. **No place named means the sidebar** for `pin`, and everywhere for `unpin`. It is the App home rule for the plus beside Apps (AH-R418).
2. **Undo stays in the chat** as long as nothing changed since, not only 8 seconds as on the dashboard: you may read the chat later (R522).
3. **It also works when a colleague's or a suspicious text is in the chat.** It only moves your own apps, at most ten times, and can be undone. Open to change by Roshan.
4. **The receipt names the app, not the dashboard** (R507). App home's own pin routes write no receipt.
5. **Several apps with one name:** the assistant gets the list and asks you (R502).
6. **When the app or dashboard is gone,** Undo says App home's words, "This can't be put back, because it or its dashboard is gone", in place of the design's "This app is gone", because it can be either (R524).

No route, field of a route, table or column is added. The event `outbox.card` gets a new `source`, `pin`, which is open to change by Roshan.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
