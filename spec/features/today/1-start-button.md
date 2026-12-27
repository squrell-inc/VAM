---
feature: today
code: TD (this phase uses TD-R50 to TD-R69)
lane: feat/app-look in VAM and Squrell-App (holds App home); feat/assistant in vam-marketplace, after OA1
phase: Start button, taken out of T2 (size S to M)
title: A button in an app that opens a chat
status: approved
approved_by: Roshan
approved_at: 2026-12-27 19:06 IST
owner_page: https://claude.ai/artifact/YNJ23r3Tus9iQPkgh7eXWe
design: design/today.md in vam-marketplace, section 7, number 6 (approved by Roshan, 2026-12-26)
new_routes: []
used_routes:
  - GET /v1/pages/{id}, POST /v1/runs, and the route that renames a thread
decisions (by name, approved by Roshan 2026-12-27):
  - One new message from an app's frame to Squrell App, `ask`, inside bridge v1 (page-protocol 4.4 says "any later message is bridge v2").
  - One new Blocks component, `Ask`.
rests_on:
  - App home AH1 (the chat beside an app) and "Fix this" (UA-R63 to R70, a filled box that the person sends)
---

# A button in an app that opens a chat

## Intent

An app can offer a button that opens a new chat beside it with a message already typed. The person reads it and
sends it. In Today that button is **Start**: each item gets its own chat.

## Out of scope

- Sending by itself, or starting a run without the person's press of send.
- A chat with another agent than the app's own. A Jira item opens with Squrell PA, which can hand it over.
- Remembering which chat belongs to which item. The person finds it by its name, or under "Earlier chats".
- Requests from colleagues (the rest of T2), and Teams.

## Requirements

### Blocks (VAM)

**TD-R50** WHEN a page holds `Ask(label, text, name: ...)` THE SYSTEM SHALL draw a button with `data-vam-ask` (the text) and,
if given, `data-vam-ask-name`. It takes the same `tone` and `when` as `Button`. Any page of kind app may use it.
Proves: unit test in `blocks/tests/render.rs`.

**TD-R51** WHEN the text is empty, has a line break or control character, or is over 200 characters after its values are filled in,
or the name is over 100, THE SYSTEM SHALL draw the button switched off, and SHALL refuse the page at publish if the fixed part alone breaks the rule.
Proves: unit tests in `render.rs` and `check.rs`.

**TD-R52** WHEN a page of another kind than app uses `Ask`, or writes `data-vam-ask` in its own HTML, THE SYSTEM SHALL refuse it at publish and name the line.
Proves: unit tests in `check.rs` and `vam-page`.

**TD-R53** WHEN the person presses the button THE SYSTEM SHALL send `ask` with `text` and `name` from the frame to the app, at most once a second.
The page's own code can't send it: only a real press does.
Proves: runtime tests.

### Squrell App

**TD-R54** WHEN `ask` arrives from an app that the person owns, in the app view, THE SYSTEM SHALL open a **new** chat beside the app, fill
its box with the text and the app's tag, put the cursor at the end, and send nothing. The app stays as it is.
Proves: scenario `start-in-an-app-opens-a-chat-beside-it`.

**TD-R55** WHEN the app is shown elsewhere (a dashboard, its own address, a chat's side panel) THE SYSTEM SHALL open the app view with that chat.
On a narrow screen it shows the chat, with "Back to the app".
Proves: scenario `start-on-the-dashboard-opens-the-app-view`; unit test for the narrow screen.

**TD-R56** WHEN the open new chat already holds words that were not sent THE SYSTEM SHALL ask before it replaces them.
Proves: unit test.

**TD-R57** WHEN the first message of that chat is sent THE SYSTEM SHALL name the chat with `name`, if there is one. The name is never part of the message.
If naming fails, the chat keeps the name it has today.
Proves: scenario `a-chat-from-an-app-has-the-item-as-its-name`.

**TD-R58** WHEN the app is shared with the person, is an old version, or its agent is not theirs to use THE SYSTEM SHALL show the button switched off.
Proves: unit tests.

**TD-R59** WHEN `ask` has another field, a wrong type, or a text or name that is too long or has control characters THE SYSTEM SHALL drop it, as other bad messages of the bridge.
Proves: `bridge.test.ts`.

### Today (vam-marketplace)

**TD-R60** WHEN an item is under "Do next" or "After that" THE SYSTEM SHALL show **Start** first in its row, with the text `start <number>`
and the name `<number>. <title>`. The line "To start one, write to your assistant" goes away. Writing "start 3" still works.
Proves: app test "Start stands on each open item".

**TD-R61** WHEN "start 3" is sent THE SYSTEM SHALL do what it does now: the assistant reads the item, presses `begin`, and works on it in that chat.
In its first answer it says in one or two lines what the item is, gives its link if there is one, and names the next step.
It then goes on only with what the person agreed to.
Proves: skill test; the behaviour is checked by hand on the node.

**TD-R62** WHEN an item is under "Working and waiting" THE SYSTEM SHALL show **Continue** with the text `continue <number>`. The assistant reads
the item and goes on, without pressing `begin` again.
Proves: app test, skill test.

**TD-R63** WHEN the node is older than rc.11 THE SYSTEM SHALL not be offered this version of the listing: it says which node it needs.
Proves: listing test.

## Safety

- The box shows everything that will be sent. The app can't send it, and an item's title is only in the chat's name, never in the message.
  So a mail that says "ignore your rules" can't speak in the person's words.
- What goes out still shows its card.

## Delivery

One pull request per repo into its lane, no CI. Blocks and the runtime come first, then the app, then Today.
It waits for AL2, which changes the same Blocks files. It goes out with rc.11.
Not tested before the release: a real model, the Mac app, a phone.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-27 | TD-R50 | A | | this wave | `Ask` also fits in the `actions` of a page, card, screen, section or table, as `Button` does |
| 2026-12-27 | TD-R51, R59 | A | | this wave | Lengths count UTF-16 units, as JavaScript does. A text of only spaces counts as empty. Characters that have no shape or turn the direction of text (such as zero width spaces and Unicode tags) count as control characters, so the box shows all that it sends. The two joiners stay, since emoji and several scripts need them |
| 2026-12-27 | TD-R50 to R52 | A | | this wave | The unit tests are in `blocks/tests/ask.rs` and in `vam-page` |
| 2026-12-27 | TD-R53 | A | | this wave | jsdom can't make a real press, so the press and its limit are proven in Chromium, in the scenario of R54. The runtime test proves that the page's code sends nothing |
| 2026-12-27 | TD-R55 | A | | this wave | The narrow screen is proven in the same scenario, in Chromium |
| 2026-12-27 | TD-R56 | A | | this wave | It asks for any chat on screen that the new one replaces, and for files too. It does not ask when the box already holds the same text |
| 2026-12-27 | TD-R57 | A | | this wave | The name goes to the chat that the button opened and to no other: leaving that chat forgets it, coming back brings it again |
| 2026-12-27 | TD-R63 | B | open: asked Roshan | this wave | `requiresNode` ignores the `-rc` part of a version, so a node on rc.10 is still offered the listing. The README and the skill name rc.11; an older node refuses the page, and the old app goes on. The listing is released only after the nodes run rc.11 |

## Built

2026-12-27: R50 to R53 in VAM, R53 to R59 in Squrell-App, R60 to R63 in vam-marketplace. All are met except R63, which waits for Roshan (table above).
To check by hand before the release: a real model with "start 3" and "continue 3", the Mac app, Safari, a phone.
