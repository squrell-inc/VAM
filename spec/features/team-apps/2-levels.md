---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 2 (size L)
title: Levels, colleagues open and press a shared app
status: verified
approved_by: "Roshan, on the card with the nine choices, all by name"
approved_at: 2026-12-30T18:53Z
spec_page: https://claude.ai/artifact/NGMCxeSP9bShxu9gn1PRs1
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 2 to 7, and questions 9.1 and 9.2"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "PUT /v1/pages/{id}/audience"   # for apps: `orgLevel`, `people`
  - "GET /v1/pages/{id}/audience"   # for apps: `orgLevel`, and `level` for each person
  - "GET /v1/pages"                 # `?shared=true`
  - "GET /v1/pages/{id}"            # a colleague reads an app; `?since=`; `level`, question 1
  - "POST /v1/pages/{id}/calls, POST /v1/pages/{id}/open"   # colleagues; 403 `level_too_low`; 404 without access, question 2
  - "PUT /v1/pages/{id}/template, POST /v1/pages/{id}/actions/{name}/start"   # 404 without access, question 2
changed_internal_messages: []
changed_requirements: [TA-R2, TA-R12, SL-R2, SL-R3, SL-R6, SL-R10, SL-R17, SL-R19, SL-R20, SL-R21, SL-R37, SL-R13, AP-R12, AP-R17, AP-R18, AP-R20, AP-R39, OA-R11, FA-R150, FA-R155, FA-R159, FA-R160, DS-R320, DS-R616, DS-R716]
id_range: phase 2 uses TA-R40 to TA-R61 (TA-R62 to TA-R69 stay free)
depends_on_specs:
  - team-apps/1-own-place.md (built)
  - full-apps/2-publish-and-press.md, 3-tables-that-change.md, 6-open-and-wake.md (built)
  - share-links/1-share-links.md, page-apps/1-page-apps.md (AP-R11 to AP-R26), page-actions/3-actions.md (OA-R11)
  - data-sets/2, 3, 6 and 7 (saving, going back, deleting, copies and restore)
locked_decisions_relied_on:
  - A shared app lives in its own place, with its own machine and data, and no agent.
  - VAM checks the person's level at every step. An agent never gets more than its person.
  - The published version is what runs. The machine sends back data only, and VAM draws the page.
  - The core is started for each request.
  - No new route in this phase. No new agent tool.
---

# TA2: Levels

Notes: code read on `feat/team-apps` `1faed170`. FA1 to FA4, FA6 and TA1 are in it. Nothing was run for this spec.

**Place**, **moved app**, **small app**, **press**, **open**, **stay** and **line** are as in TA1. A **colleague** is a person who has a level on an app
and isn't its owner. The **levels**, from low to high, are `look`, `use` and `change`. **Without access** is everybody else, an admin too.
**Its turn** is the moment when a press or an open leaves the line and may use the machine.

## Intent

You share an app with people and give each a level. They open it and press its buttons, on the same data as you. Their app can ask VAM
if anything is new. Remove a person, and the next click is refused.

## Out of scope

- **Phase 3 and 8:** everything in Squrell App. Phase 3 also decides about pins of shared apps, which need a change in VAM.
- **Phase 4:** agents. No agent can list, ask or press a shared app yet, also not for a person with a level.
- **Phase 5:** what "change" adds: a copy of the files, publishing, going back a version, the list of versions. **Until then "change" can do what "use" can.**
- **Phase 6:** `:approvers`, the field `approver`, typed values, the activity list, and `:person` (question 8).
- **Phase 7:** passing an app on. **Phase 9:** many people at once on a real node.
- Changes to pages that aren't apps, except the 404 of question 2.

## Allowed routes

None new.

**`PUT /v1/pages/{id}/audience`, the body for an app**

| `audience` | `orgLevel` | `people` |
|---|---|---|
| `owner` | must be left out | must be left out |
| `users` | must be left out | 1 to 50 |
| `org` | `look` or `use` | 0 to 50, may be left out |

One person is `{"userId": "...", "level": "look" | "use" | "change"}`, with no other field. The answer is today's body. For an app each entry of
`users` also has `level`, and with `org` there is `orgLevel`, and `users` holds the named people.

**`GET /v1/pages/{id}?since=8.41`** answers 204, or 200 with `{"version": 8, "change": 42}` and nothing else.

| Answer | When | In the design |
|---|---|---|
| 400 `level_not_allowed` | `orgLevel` is `change` | yes |
| 400 `audience_invalid` | Any other body that isn't as in the table, for an old app too | exists |
| 403 `level_too_low` | A press by a person with "look" | yes |
| 400 `input_invalid`, `field` `since` | `since` isn't two whole numbers from 0 with a point between, comes with `version` or `dataVersion`, or the page isn't an app | exists |
| 404 `page_not_found` in place of 403 `owner_only` | A press, an open, a template or an outside action by someone without access, on any page | behaviour yes, changed requirements no, question 2 |
| `level` in the answer of one page | A colleague reads it | no, question 1. The list of shared apps has it in the design |

The design also names `level_too_low` for `/open`. It can't come there: every level may open.

## What is stored

| Where | In this phase | In the design |
|---|---|---|
| `pages.org_level`, `page_audience_users.level` | New, empty for all rows that exist. Empty opens nothing | yes |
| `data_sets.change_no` | New | yes |
| The app's list in the copies | `orgLevel`, and the level of each named person, both optional | no, question 4 |
| In memory only: the last answer of an open, one for each place | Gone when VAM stops | yes, 9.2 |

## Requirements

### Sharing with levels

**TA-R40** WHEN the owner sends `PUT /v1/pages/{id}/audience` for a small app THE SYSTEM SHALL take the body of the table above, replace the audience and all levels in one commit (for a first share, the commit of the move), and answer with the levels as stored.
Proves: sharing-an-app-takes-a-level-for-each-person; Unproven (unit test: vam-orchestrator each row of the table, 50 and 51 people)
Contract: `PUT /v1/pages/{id}/audience`, `GET /v1/pages/{id}/audience`, 200
Status: met

**TA-R41** WHEN that request is wrong THE SYSTEM SHALL change nothing and answer the first of these: 404 for anyone but the owner, 400 `audience_invalid` or `level_not_allowed` for the body, 403 `org_sharing_off`, 400 `audience_invalid` for a person who can't be named, 400 `old_format`, and then the refusals of a move (TA-R4, TA-R5).
Proves: sharing-an-app-takes-a-level-for-each-person; Unproven (unit test: vam-orchestrator each pair in this order; `userIds` for an app, a person twice, no level, an unknown level, `approver`)
Contract: `PUT /v1/pages/{id}/audience`, 400, 403, 404
Status: met

**TA-R42** WHEN the page isn't an app THE SYSTEM SHALL take, store and answer the audience as today, with `userIds` and without levels.
Proves: a-page-shared-with-named-people-reads-for-them-only (existing); an-org-page-reads-for-every-active-member (existing)
Contract: none changed
Status: met

### Who gets in

**TA-R43** WHEN anyone but the owner uses an app on any route THE SYSTEM SHALL read the level fresh from the store, and give one only if the app is in its own place, the person is active and no App key is used: the stored level of a named person under `users` or `org`, or `orgLevel` under `org`, whichever is higher.
Proves: the-whole-company-has-a-level-and-named-people-a-higher-one; Unproven (unit test: vam-orchestrator a row and an `org` of phase 1 without a level stay closed, an app in a workspace with a stored audience, the seeded `operator` and `local`, an App key)
Status: met

**TA-R44** WHEN sharing with the whole company is switched off THE SYSTEM SHALL stop counting `orgLevel` from the next check on and keep it stored, while named people keep their own level, also in an app with `org` (question 3).
Proves: the-whole-company-has-a-level-and-named-people-a-higher-one
Status: met

**TA-R45** WHEN a level changes or access ends while something of that person is under way THE SYSTEM SHALL do this:

| Under way | What happens |
|---|---|
| A press waits in the line | Checked again at its turn. Access gone: 404 `page_not_found`. Now "look": 403 `level_too_low`. Nothing ran, and its key is free again |
| A retry waits for the answer of the first press with its key | Checked again right before that answer is given, with the same two refusals |
| An open waits, or could get a shared answer | Checked again at its turn, and right before a shared answer. Access gone: 404 |
| A press or open runs in the machine | It ends as usual, and the person gets the answer |
| The app is open on the screen | The next stay, `?since=`, open or press is refused with 404. The machine isn't stopped: others may use it |

Proves: a-removed-person-is-refused-at-the-next-click; Unproven (unit test: vam-orchestrator each row, also with sharing switched off or the person deactivated while a press waits)
Contract: `POST /v1/pages/{id}/calls`, `/open`, 403, 404
Status: met

**TA-R46** WHEN someone without access names a page of any kind on a route of table A THE SYSTEM SHALL answer the 404 of a page that doesn't exist, before it looks at the kind of page, a stored answer or anything else of it, and keep no press row (question 2).
Proves: someone-without-access-cannot-tell-that-an-app-exists; a-removed-person-is-refused-at-the-next-click (the key of an earlier press gives no old answer)
Contract: `POST /v1/pages/{id}/calls`, `/open`, `/actions/{name}/start`, `PUT /v1/pages/{id}/template`, 404
Status: met

### What a colleague can do

**TA-R47** WHEN a colleague of any level opens a shared app or stays in it THE SYSTEM SHALL do what it does for the owner (FA-R150 to FA-R169), also start the machine and make missing tables, and count the 120 a minute for each person.
Proves: a-colleague-opens-and-presses-a-shared-app; a-person-with-look-opens-but-cannot-press
Contract: `POST /v1/pages/{id}/open`, 200, 204
Status: met

**TA-R48** WHEN a colleague with "use" or "change" presses a button THE SYSTEM SHALL press it once as that person: their name goes to the app, their user id into the press row and the data history, and it counts against their own 30 presses a minute, never the owner's.
Proves: a-colleague-opens-and-presses-a-shared-app, a-button-saves-who-pressed-it; Unproven (unit test: vam-orchestrator 31 presses of one person beside one of the owner)
Contract: `POST /v1/pages/{id}/calls`, 200
Status: met
Note: met by TA-R179.

**TA-R49** WHEN a person with "look" presses a button THE SYSTEM SHALL answer 403 `level_too_low` before the key, the button and the values are looked at, count nothing against the 30, and keep the press as refused without its key, so that the same key works once the person has "use".
Proves: a-person-with-look-opens-but-cannot-press
Contract: `POST /v1/pages/{id}/calls`, 403
Status: met

**TA-R50** WHEN a colleague reads a shared app with `GET /v1/pages/{id}` THE SYSTEM SHALL answer the newest version as table B says, start no machine, and count the read in the owner's list of readers (SL-R13).
Proves: a-colleague-opens-and-presses-a-shared-app; Unproven (unit test: vam-orchestrator each row of table B; a page that can't be drawn gives no reason)
Contract: `GET /v1/pages/{id}`, 200; schemas `Page`, `PageRead`
Status: met

**TA-R51** WHEN a colleague of any level uses a route that table A keeps for the owner THE SYSTEM SHALL refuse it with the answer in that table and change nothing, except where the table lets an admin do it.
Proves: only-the-owner-manages-a-shared-app
Contract: none changed
Status: met

**TA-R52** WHEN a person sends `GET /v1/pages?shared=true` THE SYSTEM SHALL list the apps on which they have a level now, by name or through the whole company (question 6), each as table B shows a page, with `level`, newest first and with today's paging and `kind`, while the list without the parameter still has only the caller's own pages.
Proves: an-app-shared-with-you-is-in-your-list; Unproven (unit test: vam-orchestrator paging when apps without access lie between, own apps are left out)
Contract: `GET /v1/pages`, `shared`; schema `Page`, `level`
Status: met

**TA-R53** WHEN the owner's account is closed THE SYSTEM SHALL let colleagues go on with a shared app as before, while pages that aren't apps close as today, and leave sharing and deleting the app waiting for phase 7.
Proves: a-shared-app-works-after-its-owners-account-is-closed
Status: met

### Anything new?

**TA-R54** WHEN a change to an app's data is saved THE SYSTEM SHALL raise its `change_no` as table C says, after the history has the change and before the person who made it gets the answer.
Proves: an-open-app-hears-of-a-change-and-wakes-no-machine; Unproven (unit test: vam-orchestrator each row of table C, and VAM stopped between the save and the number)
Status: met

**TA-R55** WHEN someone who may read an app sends `?since=<version>.<change>` THE SYSTEM SHALL answer 204 if both numbers are the current ones, else 200 with the current ones, also when they are lower than those sent, from its own database alone: no machine, no history file, no place in the line, no stay and no entry among the readers.
Proves: an-open-app-hears-of-a-change-and-wakes-no-machine; Unproven (unit test: vam-orchestrator bad values; an app without data has change 0; a document is refused with 400; nothing is written)
Contract: `GET /v1/pages/{id}`, `since`, 200, 204, 400, 404
Status: met

### One answer for the same screen

**TA-R56** WHEN an app in its own place is opened and VAM still has the data of a good look at it that counts (TA-R57) THE SYSTEM SHALL check the caller, draw the page from that data and answer without the line and the machine, with `coldStart` false, and count it as an open for the machine's sleep and for the person's 120 a minute.
Proves: Unproven (unit test: vam-orchestrator 50 opens of different people after one press make one look, each is checked, one without access among them gets 404; a scenario can't see how often the machine was asked)
Contract: none changed (`POST /v1/pages/{id}/open`)
Status: met

**TA-R57** WHEN VAM decides whether such data still counts THE SYSTEM SHALL use it only if it is of the version published now, nothing but opens had a turn in the place since, and the look began at most 10 seconds ago (question 5); a look that failed is never shared.
Proves: Unproven (unit test: vam-orchestrator each reason alone: a press, one whose save failed, going back, deleting data, the machine put to sleep, 11 seconds, a failed look)
Status: met

### The line

**TA-R58** WHEN presses wait for an app in its own place THE SYSTEM SHALL let at most 30 wait, of which 4 from one person, the owner too, each for at most 15 s from joining the line, and answer any other press 429 `app_busy` with `Retry-After`, while behind a running open one more may wait, of all and of one person, with 15 s from the end of the open (FA-R160), and an app in a workspace keeps its line of 4.
Proves: Unproven (unit test: vam-orchestrator 30 and 31 waiting from eight people, the fifth of one person while others still get in, 15 s for the last and not only for the first in the line, behind an open, a private app); phase 9 measures it
Contract: none changed (429 `app_busy`)
Status: met

### The notice

**TA-R59** WHEN an audience is saved that gives a level to a named person who had none by name before THE SYSTEM SHALL write one notice `app.shared` for that person in the same commit: "<owner> shared <app> with you", severity `info`, which opens the app and names no workspace and no agent, and none for the owner or for people who get in only through the whole company.
Proves: a-colleague-is-told-once-that-an-app-was-shared; Unproven (unit test: vam-orchestrator a long title, the first share that is refused sends nothing, a person named in phase 1 without a level)
Contract: the kinds of `GET /v1/notifications`
Status: met

**TA-R60** WHEN a level changes, the same list is saved again, sharing changes between `users` and `org` with the person still named, or a copy is restored THE SYSTEM SHALL send nobody a second notice, and clear the open notice only when a save of the audience ends the person's access or the app is deleted, so that a person who is named again later gets a new one in place of any old one (question 7).
Proves: a-colleague-is-told-once-that-an-app-was-shared; a-removed-person-is-refused-at-the-next-click
Status: met

### Copies and restore

**TA-R61** WHEN a shared app is copied and restored on an empty machine THE SYSTEM SHALL bring back the audience with the levels of the copy, also the people named beside `org`, send a new list when only a level changed, and start `change_no` above every number given out before (questions 4 and 5), while a copy without levels brings the app back for its owner alone.
Proves: a-moved-app-comes-back-in-its-own-place-after-a-restore (existing, changed); Unproven (unit test: vam-storage a list with and without levels; vam-orchestrator a level change sends a new list)
Status: met

## Tables

**A. What each level can do in this phase.** "404" is the answer of a page that doesn't exist.

| Route | Look | Use, change | Owner | Without access |
|---|---|---|---|---|
| `GET /v1/pages/{id}` | newest version, table B | the same | yes | 404 |
| ... `?since=` | yes | yes | yes | 404 |
| ... an older `version`, or `dataVersion` | 404 | 404 | yes | 404 |
| `GET /v1/pages?shared=true` | listed | listed | not listed | not listed |
| `POST .../open`, an open or a stay | yes | yes | yes | 404, question 2 |
| `POST .../calls` | 403 `level_too_low` | yes | yes | 404, question 2 |
| `GET .../versions` | 404 | 404, phase 5 opens it to "change" | yes | 404 |
| `GET`, `PUT .../audience`; `DELETE /v1/pages/{id}` | 404 | 404 | yes | 404 |
| `GET .../data`, `POST .../data/restore` | 404 | 404 | yes | 404 |
| `DELETE .../data` | 404 | 404 | yes | 404. An admin may with any level or none, as today (question 9) |
| `PUT .../template` | 403 `owner_only` | 403 `owner_only` | yes | 404, question 2 |
| `DELETE .../template` | 404 | 404 | yes | 404. An admin may with any level or none, as today (question 9) |
| `POST .../actions/{name}/start` | 403 `owner_only` | 403 `owner_only` | 404: a small app has no outside action | 404, question 2 |
| `POST .../actions/confirm/{id}` | 404 | 404 | 404 | 404 |
| `GET .../assets/{path}` | 404 | 404 | 404: an app has none | 404 |
| `POST /v1/pins` with the app | yes | yes | yes | 404 |

`GET /v1/page-templates` and `.../{id}/copy` stay as they are: when the owner makes an app a template, the company sees its title and owner and may copy it without its data. The owner chose that, and a level neither gives nor takes it. An App key is refused on every one of these routes, as today.

**B. What the page answer shows a colleague**

| Part | |
|---|---|
| `viewerMode` | `viewer` |
| `page` | As the owner's, also with the name of the agent that built it, as for a shared page today. With `level` (question 1), without `spaceId`, `path` and `originThreadId`. The last one names a chat of the owner. For other pages it stays as today |
| `version` | Number, time, `html`, `clean` with no warnings, `assets`. Not `files`, the names and sizes of the app's source files. `effects` is empty, as for the owner of a small app |
| `audience`, `shareUrl`, `data` | Left out |
| A page that can't be drawn | 503 without the reason, as for a viewer today |

The answers of a press and an open are the owner's. They hold rows, a message and the page, and nothing about the workspace. The text of an error can name a file and a line of the app.

**C. When `change_no` goes up.** Also for private apps, because the number belongs to the data.

| What | |
|---|---|
| A press, or the tables, changes and repairs that a press or an open sets off, adds a version to the history | one up for each version |
| A change that couldn't be saved is saved later, by the next press or at the end of the machine | one up then, not before |
| An agent's change in a private app, at its save | one up |
| Going back in the data | one up. The same data already: no change |
| Deleting the data, also when a delete that was cut off is finished | one up. Already empty: no change |
| A press that changed nothing, an open, a stay, a new version of the app, the move, a new level | no change |
| VAM starts | one up for each app with data, because a stop between a save and its number could hide a change (question 5) |
| A row is made for new data; for a restored app | 1; the time of the restore in seconds, which is above any count (question 5) |

It is a counter of its own and not the number in the history file: that one can fall when a damaged history is replaced (`history_file/clear.rs:148`).

**D. Other rules that meet a shared app**

| Case | What a colleague gets |
|---|---|
| Their own account is closed | Their keys are refused at the door, as today. A press that waits is refused (TA-R45). The next save of the audience drops their name (SL-R38) |
| The company's rules for apps (FA9) | Nothing. They are text for agents that build apps, "no lock", and touch no open and no press |
| The owner goes back in the data or deletes it | As for the owner: a press waits its turn, and the next open shows the data of then |
| A change to the tables fails at an open | 422 `app_change_failed`. Only the owner can go to newer data |

## Notes for the builder

- `may_press` (`app_call.rs`) is the one gate of a press, an open and a stay. It gives back the owner, and the callers use that as "who pressed": the rate (`app_call.rs:348`), the name (`:353`), the
  history (`:1416`) and the rate of opens (`app_open.rs:139`). The machine needs the owner, all of these need the caller.
- A press writes its row and looks for its key before the gate (`handle`, `app_call.rs:155`). The check of TA-R46 and TA-R49 must come before that, or an old key still gives rows to a removed person.
- At its turn a press looks only whether the page still exists, and asks `may_press` again only if the app moved (`admit`, `turn_where_the_app_is`). TA-R45 needs it always. An open already asks again (`in_the_turn`).
- `page_access` (`page_share.rs`) refuses everyone when the owner is deactivated. TA-R53 changes that for apps in a place only. Nothing that starts an app's machine looked at the owner's state, as far as I read.
- `set_page_audience_in` deletes all named rows and writes them again. For TA-R59 read who had a level first. It also runs in the commit of the move, so both ways get the notice.
- The one place of nearly all saves is `DataSession::save` (`data_sets/saving.rs:133`). The others are `go_back_locked` and `carry_out` in `page_data.rs`, and the rows made in `data_sets.rs:354` and `restore/switch.rs:470`.
- The line counts 15 s only for the first in it (`front_since`, `app_queue.rs:258`), knows no person, and has one limit for all workspaces (`:245`).
- Keep the data of the look, not the drawn page: the drawing happens after the turn is given back. Drop it when anything but an open takes the turn, a hold and the idle sweep too.
- `copies/facts.rs:134` names people only for `users`. With `org` they are needed too, also for the list of known people.
- The first line of `notifications.rs` says that no text of an agent goes into a notice. The title of a moved app already does, cut to one line (`one_line`, TA-R21). Do the same here.

## Tested

In the design only: the line of 30, in a simulation. Nothing was tried for this spec. Only read in code: everything else.
Not tried: many people on a real node, an open that waits while presses keep coming, closing an owner's account while the app is open.

## Scenarios

All new and `needs: process`, with `agent-that-builds-apps`. The owner is `org-admin`, and colleagues are `org-member` pieces with names of their own. No new stand-in and no new
step is needed. `vam-e2e` gets the new kind in its list of notices.

| Scenario | What it shows |
|---|---|
| `sharing-an-app-takes-a-level-for-each-person` | `users` with "look", then "use" for the same person, then `org` with "look" and a named person with "change": 200 with the levels. `orgLevel` `change`: 400 `level_not_allowed`. `userIds`, no level, `approver`: 400, and the audience is as before |
| `a-colleague-opens-and-presses-a-shared-app` | A person with "use" reads, opens, stays and presses. The owner opens and sees the row, and the data history names the colleague. The page has no `path`, `spaceId` and `originThreadId`. The list of readers has the colleague |
| `a-person-with-look-opens-but-cannot-press` | Open 200, stay 204, press 403 `level_too_low`, no new row. The owner gives "use": the press works |
| `the-whole-company-has-a-level-and-named-people-a-higher-one` | `org` with "look", one person named with "use". A third member opens and can't press, the named one presses. The switch goes off: 404 for the third, and the named one still presses. On again: the third opens |
| `a-removed-person-is-refused-at-the-next-click` | A press works. The owner stops sharing. Read, `?since=`, open, stay and press: 404. The same press with its old key: 404. Shared again: all rows are there |
| `someone-without-access-cannot-tell-that-an-app-exists` | A member and an admin send a press, an open, a stay, a template and an outside action to a shared app of someone else and to an id that doesn't exist: the same status and body |
| `only-the-owner-manages-a-shared-app` | A person with "change" tries the versions, an older version, the audience, the data, going back, deleting and the template: refused as in table A. The app is as before |
| `an-app-shared-with-you-is-in-your-list` | Nothing at first. After the share: title, owner, level. Without `shared` the app isn't there. A new level shows, and after the removal the list is empty |
| `a-colleague-is-told-once-that-an-app-was-shared` | One notice with owner and title. A new level and the same list again: still one. `org` for all: a third member gets none. Removed: it is cleared. Named again: a new one |
| `an-open-app-hears-of-a-change-and-wakes-no-machine` | `VAMD_APP_IDLE_SECS` is 10. `?since=0.0` gives the numbers, the same numbers give 204. A colleague's press, going back and deleting the data each give 200 with new ones. After asking for 25 s the next open has `coldStart` true |
| `a-shared-app-works-after-its-owners-account-is-closed` | The owner is a member who built and shared the app. An admin closes the account. The colleague opens, presses and has the app in the list. A shared document of the owner is 404 |

**Existing scenarios that change**

| Scenario | Change |
|---|---|
| `a-shared-app-is-not-open-to-colleagues-yet` | Goes. The new ones replace it (TA-R2 ends with this phase) |
| `a-moved-app-comes-back-in-its-own-place-after-a-restore` | The colleague has "use", and presses after the restore |
| The other 15 of TA1 that share an app | Only the body: `people` with a level, or `orgLevel` |
| `an-app-call-by-someone-other-than-the-owner-is-refused`, `only-the-owner-opens-an-app-and-an-old-app-says-so`, `only-the-owner-can-start-confirm-or-cancel-an-outside-action` | 404 in place of 403 for someone without access, question 2 |

Must stay green: `a-page-shared-with-named-people-reads-for-them-only`, `an-org-page-reads-for-every-active-member`, `turning-org-sharing-off-hides-org-pages`, `a-viewer-cannot-see-or-change-the-audience`,
`a-bad-audience-is-refused`, `the-owner-sees-who-opened-a-shared-page`, `only-the-owner-sees-app-data-and-an-admin-can-delete-it`, `an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it`.

## Safety

- Closed is the default. A stored audience without a level, an app that isn't in a place and a level that can't be read all give nothing.
- "Look" shows the screens in this phase. From phase 4 it is all the data, through a person's agent. The Share window must say so from the start.
- A shared answer is only data of the app's questions, which are the same for everybody. Who may have it is checked for each person.
- Colleagues' presses run in the place, which has no secrets, no internet and nothing of the owner's workspace.
- After a restore the levels are those of the copy. A person who was removed after the copy was made has access again, as for every shared page today.
- `?since=` costs one request each 5 seconds for each open app. A key may send 30 a second, so it needs no limit of its own.

## Delivery

- Three pull requests into `feat/team-apps`: (1) levels, the check, tables A and B, the list, a closed owner's account; (2) `change_no`, `?since=`, the shared answer and the line; (3) the notice, copies and restore.
- (1) is a security change: who gets in. It needs its own review, with the order of checks on every route of table A.
- Update `docs/api/openapi.yaml` (the bodies, `shared`, `since`, `level`, the new codes, who may call), the types made from it, `docs/src/content/docs/orchestrator/notifications.md` and `AGENTS.md`.
- Nothing is released before phase 5, as TA1 says.

## Hand-offs

- **Phase 3, the open app:** ask `?since=` first, then open, and keep the numbers of that answer. So the screen is never older than its numbers. After an own press the next `?since=` says "new" once, and the open that follows usually costs no look.
- **Phase 3, refusals:** 403 `level_too_low` means that the level changed: read the page again. A 404 means that access ended. `?since=` doesn't tell a new level.
- **Phase 3, pins:** VAM pins only the caller's own pages today (`pins.rs:473`, `api/pins.rs:130`). Pins of shared apps need a change there, which the design gives to no phase in VAM.
- **Phase 3, a failed table change:** "Fix this" is for the owner. A colleague needs other words.
- **Phase 4:** an agent's press counts for its person, in the 4 of the line and in the 30 a minute.
- **Phase 5:** the versions open to "change". A new version ends the shared answer by TA-R57.
- **Phase 6:** `approver` in `people` is refused until then, so that nobody believes that it was saved. Refused presses of "look" are kept already. Shares and level changes made before `app_events` exists aren't in the activity list.
- **Phase 7:** until an app of a closed account is passed on, nobody can stop sharing it, and nobody hears that its data wasn't saved: that notice goes to the owner.
- **Phase 9:** measure opens too. An open goes last, so on an app that is pressed all the time it may answer "busy" after 15 s. The simulation in the design counted presses only.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-31 | TA-R51 | B | coordinator for Roshan 2026-12-30 19:26Z | | A new route, `PUT /v1/pages/{id}/owner`, for the owner and, for a closed account, an admin (TA-R200). From team-apps/7-owners.md |
| 2026-12-31 | TA-R53 | B | coordinator for Roshan 2026-12-30 19:26Z | | Sharing and deleting a shared app of a closed account no longer wait for good: an admin passes it on (TA-R200). From team-apps/7-owners.md |
| 2026-12-31 | TA-R59 | B | coordinator for Roshan 2026-12-30 19:26Z | | A second kind of notice about shared apps, `app.passed_on` (TA-R205). From team-apps/7-owners.md |
| 2026-12-30 | TA-R2, TA-R12 | B | Roshan 2026-12-30 18:53Z | | Colleagues with a level get in, and the line of a place is 30 (TA-R43, TA-R58). In the design |
| 2026-12-30 | TA-R51 | B | coordinator for Roshan 2026-12-30 19:18Z | | Table A, POST /v1/pins: "404 until phase 3" ends (TA-R70). From team-apps/3-pins-of-shared-apps.md |
| 2026-12-30 | SL-R2, SL-R3, SL-R10, SL-R17, SL-R19, SL-R20, SL-R21 | B | Roshan 2026-12-30 18:53Z | | For apps: levels, people beside `org`, a closed owner's account, and what a colleague sees (TA-R40 to TA-R43, TA-R50, TA-R53). In the design |
| 2026-12-30 | SL-R37 | B | Roshan 2026-12-30 18:53Z | | `?shared=true` lists shared apps (TA-R52). In the design |
| 2026-12-30 | SL-R6 | B | Roshan 2026-12-30 18:53Z | | For apps, named people keep their level when the switch is off (TA-R44). **Question 3** |
| 2026-12-30 | AP-R12, FA-R150, FA-R155 | B | Roshan 2026-12-30 18:53Z | | Colleagues press and open: in the design. 404 without access: **question 2** |
| 2026-12-30 | AP-R20 | B | Roshan 2026-12-30 18:53Z | | A call without access keeps no row (**question 2**), and a refused one of "look" keeps no key (TA-R46, TA-R49) |
| 2026-12-30 | SL-R13 | B | Roshan 2026-12-30 18:53Z | | `?since=` isn't counted as a read (TA-R55). In the design: it reads only VAM's own records |
| 2026-12-30 | DS-R320 | B | Roshan 2026-12-30 18:53Z | | Going back in the data of an app in a place waits by the new rules of the line (TA-R58). Follows from the design |
| 2026-12-30 | AP-R39, OA-R11 | B | Roshan 2026-12-30 18:53Z | | 404 without access (TA-R46). **Question 2** |
| 2026-12-30 | AP-R17, FA-R160 | B | Roshan 2026-12-30 18:53Z | | In a place 30 wait, 4 from one person, and the 15 s count from joining the line (TA-R58). In the design |
| 2026-12-30 | AP-R18 | B | Roshan 2026-12-30 18:53Z | | The answer to an old key is given only to a person who may still press (TA-R46, TA-R49). Follows from "checked each time" in the design |
| 2026-12-30 | FA-R159 | B | Roshan 2026-12-30 18:53Z | | Opens of an app in a place share an answer (TA-R56). In the design |
| 2026-12-30 | DS-R616, DS-R716 | B | Roshan 2026-12-30 18:53Z | | The list has the levels (TA-R61). **Question 4** |
| 2026-12-30 | TA-R40, TA-R41 | B | coordinator for Roshan | | `approver` is taken for a named person in place of 400 (TA-R176) |
| 2026-12-30 | TA-R49 | B | coordinator for Roshan | | Kept refusals have a limit (TA-R172) |
| 2026-12-30 | TA-R61 | B | coordinator for Roshan | | The copies hold the approvers (TA-R178) |
| 2026-12-30 | TA-R48 | B | coordinator for Roshan | | Met by TA-R179: the name of the person who pressed goes to the app |
| 2026-12-31 | TA-R58 | B | coordinator for Roshan | | Questions and presses of agents count among the 4 of their person in the line (team-apps TA-R108) |
| 2026-12-30 | TA-R51 | B | coordinator for Roshan | | The versions open to "change" (team-apps TA-R150) |

The build adds the same row to the other spec, in the pull request that makes the change.

## Questions to the owner

Answered by Roshan on 2026-12-30 18:53Z: the recommended answer to all nine.

All nine are **not in the design**, or differ from it.

1. **May the answer of one page also say your level?** The design has it only in the list of shared apps. Without it, an app that you open by its link doesn't know which buttons to offer. **Recommended: yes**, the same field `level`.
2. **May everyone without access get "not found" on a press and an open too, and on making a template and starting an outside action?** The design wants that nobody learns that an app exists. Today these four say "only the owner", which gives it away. It changes six requirements of
   other specs and three scenarios, and holds for private apps and all other pages too. **Recommended: yes.** One rule for all is simpler and safer.
3. **An admin switches off sharing with the whole company: do people keep the level that you gave them by name in such an app?** Today such a page closes for everyone but its owner. **Recommended: yes.** You chose these people yourself, and the switch is about the whole company.
4. **May the list in the copies also hold the levels, as optional fields?** **Recommended: yes.** Else a restore brings the app back for you alone, and you share it again by hand.
5. **May these three small rules hold?** (a) A shared answer is at most 10 seconds old, because a question may depend on the time of day. (b) The change number goes up by one when VAM starts, so no change stays hidden; each open app then refreshes once.
   (c) After a restore it starts at the time of the restore, so an app that was open notices. **Recommended: yes.**
6. **Are apps for the whole company in everyone's "Shared with you"?** The design says "apps shared with you", and sends no notice for these. **Recommended: yes.** Else people find them only by a link. The other way is a shorter list.
7. **May the notice be cleared when access ends, and come again when you name the person again later?** The design says only that newly named people get one. **Recommended: yes.** Else a notice leads to "not found".
8. **Which phase takes what the design leaves open?** **Recommended:** colleagues go on after the owner's account is closed: **this phase**, because the check is written here. The value `:person` (your answer 9.3): **phase 6**, with "approvers only", because
   both change the app format. The one field for the admin (9.5): **phase 7**. Pins of shared apps inside VAM: **phase 3**.
9. **May an admin still delete an app's data and stop it being a template?** The design's table says "no" for an admin and deleting. Today an admin may, without seeing the data (DS-R307, AP-R41). **Recommended: keep it.** Else nobody could delete the data of a person who has left before phase 7.
