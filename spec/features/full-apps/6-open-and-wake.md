---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA6 (size M)
title: Open and wake, an open app shows the newest data and stays awake
status: verified
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all nine questions, by name"
approved_at: 2026-12-29T12:09Z
spec_page: https://claude.ai/artifact/DYiiwha3p3D6spEtS4cDgd
design: "design/full-apps-small-app.md (approved 2026-12-29), sections 2, 4, 5 and 6"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes:
  - "POST /v1/pages/{id}/open"
changed_routes: []          # an upload and a change of the agent's version are refused less often, question 2
changed_internal_messages: []   # the look and the prepare of FA2 and FA3 are enough
changed_requirements: [AP-R17, AP-R22, AP-R23, AP-R25, AP-R26, DS-R220, FA-R39, FA-R42, FA-R44, FA-R69, FA-R76]
id_range: FA6 uses FA-R150 to FA-R169 (FA-R170 to FA-R179 stay free)
depends_on_specs:
  - full-apps/1-the-core.md, 2-publish-and-press.md, 3-tables-that-change.md (all of them)
  - page-apps/1-page-apps.md (AP-R16 to AP-R26, AP-R35), page-live-update/1 (PL-R1 to PL-R6)
  - data-sets/2-data-moves-in.md, 3-history-and-going-back.md
locked_decisions_relied_on:
  - One new route, `POST /v1/pages/{id}/open`. No new agent tool.
  - What runs is the published version. The machine sends back only data, and VAM draws the page.
  - The core is started for each request. Keeping it running is FA8's choice.
  - Old apps keep working on the lane until its last part.
---

# FA6: Open and wake

Notes: code read on `feat/full-apps` `3e0ce5d7`. FA1, FA2 and FA3 are not in it, so their specs count.

**Small app**, **old app**, **look**, **prepare**, **press**, the **line** and the **picture** are as in FA2. An **open** is
`{}` on the new route, and a **stay** is `{"stay": true}`. The **app's machine** is a machine that VAM started for an app and not
for an agent's run. It belongs to the workspace, so all apps in it share it. **Awake** means that it is running.

## Intent

You open an app, VAM wakes its machine and shows the newest data, and the machine stays awake while you look.

## Out of scope

- Squrell App's side: when it opens, when it sends a stay, and its words (FA7).
- Measuring on the server, and speed fixes such as keeping the core running (FA8). `try_app` and the guide (FA4).

## Allowed routes

`POST /v1/pages/{id}/open`, and no other.

## Requirements

### Opening

**FA-R150** WHEN someone calls the route THE SYSTEM SHALL let in whom a press lets in, for an open and for a stay: the owner of the app, with the same sign-in, while the workspace exists and its agent may still be used. App keys are refused. A page that is no small app, so also an old app, answers 404 `not_an_app`: its program has no look (question 1).
Proves: only-the-owner-opens-an-app-and-an-old-app-says-so; Unproven (unit test: vam-orchestrator an agent that may no longer be used, a deleted workspace, an app key, a page that is no app)
Status: met

**FA-R151** WHEN the body is read THE SYSTEM SHALL accept `{}`, `{"stay": false}` and `{"stay": true}`. Anything else is 400 `input_invalid`. An open needs no `Idempotency-Key`, because it can be sent again without harm.
Proves: Unproven (unit test: vam-orchestrator no body, a list, `"stay": 1`, an unknown field)
Status: met

**FA-R152** WHEN an app is opened THE SYSTEM SHALL wait for its place (FA-R159), read the page again, get the machine (FA-R161), and send one look with the files of the version that is published now. Then it gives its place back, and draws the page from the data of the look and the blocks of the version it looked at, also when a newer one was published since. `page.version` names it. The drawing is today's, with "There are more rows" (FA-R48). Nothing is saved after the look (FA-R41).
Proves: opening-an-app-wakes-it-and-shows-the-newest-data; Unproven (unit test: vam-orchestrator a publish while the open waits, and one right after the look)
Status: met (the microVM scenario runs in the release PR)

**FA-R153** WHEN the look answers `needs` THE SYSTEM SHALL, still in its place, send one prepare that saves. Its answer is the screen, so no second look follows. The history then gets one version, only if the data changed, and never with an agent or a press as its author:

| `needs` | When it happens | Cause in the history, by `vam` |
|---|---|---|
| `tables` | A copy of an app, or its data was deleted | `tables_changed` |
| `changes` | After going back, or the prepare at publishing failed | `tables_changed` |
| `repair` | A press was cut off | `agent_edit`, the word of today for a change in an app's machine that no press made (question 6) |

vamd gives the permit to save, with its cause, before it knows what the prepare did. So a repair that also runs missing changes is kept as `agent_edit` too. That needs a cut-off press and a failed change at the same time. If VAM can't save, the open is still answered, and the next press or the end of the machine tries again (DS-R226).
Proves: opening-a-copy-of-an-app-makes-its-tables; opening-an-app-after-going-back-runs-the-change-again; Unproven (unit test: vam-orchestrator a repair, a repair without a change adds no version, a repair with a missing change, a failed save)
Status: met

**FA-R154** WHEN the open worked THE SYSTEM SHALL answer 200 with `status` `ok`, `page` (`version` and `clean`, as after a press), `coldStart` (true if this open started the machine) and `durationMs`. It has no `state`, `callId` or `durable`. If the page can't be drawn or is too large, `page` is missing, as after a press (PL-R6), and VAM logs a warning.
Proves: opening-an-app-wakes-it-and-shows-the-newest-data; Unproven (unit test: vam-orchestrator a page that can't be drawn)
Status: met

**FA-R155** WHEN an open fails THE SYSTEM SHALL use the codes and shapes of a press:

| What happened | The answer |
|---|---|
| Not the owner; the agent may not be used | 403 `owner_only`; 403 `agent_not_runnable` |
| No small app; the page or workspace is gone | 404 `not_an_app`; 404 `page_not_found` |
| The core says `app_faults`, `damaged`, `too_much_data`, or `refused` (the tables can't be made, for example on a full disk) | 422 `app_error`, with `appCode` and `appMessage` |
| The core says `change_failed` | 422 `app_change_failed`, with `appCode` and `appMessage`. vamd adds "Go to newer data in the history, or delete the data." |
| The changes were made, but a question failed after them | VAM saves them, then 422 `app_error` with `appCode` `app_faults` |
| The core says `needs` again after a good prepare, or prints no answer; ends with another code | 422 `handler_bad_output`; 422 `handler_exit` |
| `too_slow`, or killed by the guest | 504 `handler_timeout` |
| Too many opens; `busy`, or no place in time, or a waiting run | 429 `rate_limited`; 429 `app_busy`. Both with `Retry-After` |
| No free machine place; the machine doesn't start or has no `vam-app` (FA-R33) | 503 `node_full` with `Retry-After`; 503 `machine_unavailable` |
| The data can't be used now, for example while it is deleted; VAM's own store fails | 503 `app_data_unavailable`; 503 `storage_unavailable` |

On a press `change_failed` stays `app_error` (FA-R75). A failed open changes no picture, so the page still opens with its last screen.
Proves: opening-an-app-whose-change-fails-says-so-and-keeps-the-data; Unproven (unit test: vam-orchestrator each row)
Status: met

**FA-R156** WHEN an open runs THE SYSTEM SHALL allow 5 s for the look, and for a prepare the limits of FA-R69: 5 s, or 10 s if it runs changes. A look that answers `needs` runs no question, so it takes almost no time. So the 5 s of the design hold for every open but the few that change tables, and one that needs a prepare may take a little more (question 4). vamd sends 10 s with each prepare, and the core itself stops at 5 s when no change is missing. Waiting for a place and starting the machine come before it, with the limits of a press. For the look of an open vamd waits 2 s longer than the guest and not 10, because the 10 are for saving.
Proves: Unproven (unit test: vam-orchestrator a guest that never answers a look is given up after 8 s, a prepare after 21 s: 10, 1 for the guest and 10 for saving)
Status: met (the microVM scenario runs in the release PR)

**FA-R157** WHEN an open worked without a prepare THE SYSTEM SHALL leave the picture as it is (question 5). So reading the page without the machine, as a dashboard does, shows the screen of the last save. It can be older than what the open showed in two cases: an agent's script changed the data, or a question depends on today's date. The next press mends that. An open never makes a new version only for the picture.
Proves: opening-an-app-changes-nothing-and-leaves-no-trace
Status: met

**FA-R158** WHEN an app is opened THE SYSTEM SHALL write no press row and no line on a receipt, also when it uses the machine of a live run and when it sends a prepare. It adds no version but that of FA-R153. A stay writes nothing at all.
Proves: opening-an-app-changes-nothing-and-leaves-no-trace; opening-an-app-while-its-agent-works-uses-that-machine
Status: met

### Never in the way

**FA-R159** WHEN an open needs its place THE SYSTEM SHALL let it go last (question 3): it starts only when nothing runs in the workspace's line and nobody waits there. It takes none of the 4 waiting places. After 15 s in all it answers 429 `app_busy`. While it waits for a run's machine to start or to go away, it gives its place back and tries again within the same 15 s. Opens don't share an answer: a second one runs after the first and finds the machine awake.
Proves: Unproven (unit test: vam-orchestrator an open behind four presses runs last, 15 s, two opens at once, a press while an open waits for a run's machine)
Status: met

**FA-R160** WHEN a press comes while an open has the place THE SYSTEM SHALL let it wait, on top of the 4, and start its 15 s only when the open is over. So no press is refused because of an open. It then uses the machine that the open woke. The same holds for all others in the line: an agent's press, a question to the data, a publish, going back. A press waits for the rest of the machine's start, which it would need anyway, and for the look.
Proves: a-press-right-after-opening-waits-and-works; Unproven (unit test: vam-orchestrator five presses behind an open all run and the sixth is refused, an open of 40 s)
Status: met

**FA-R161** WHEN an open finds no machine THE SYSTEM SHALL start the app's machine as a press does (AP-R22), but only while fewer than 56 of the node's 64 places are taken. Else it answers 503 `node_full`. A press may use all 64, as today. An app whose machine is awake opens also on a full node.
Proves: Unproven (unit test: vam-orchestrator 55, 56 and 64 places taken, an open and a press; an awake machine at 64)
Status: met

**FA-R162** WHEN an agent's run holds the workspace THE SYSTEM SHALL never stop, resume or delay it for an open:

| The run | The open |
|---|---|
| Works, or waits for an approval with its machine on | Looks in that machine, as a press does. `coldStart` is false |
| Its machine is starting, or going away after the run | Waits as in FA-R159 |
| Waits without a machine, for an approval or to go on | 429 `app_busy` at once. A stay answers 204 |

Proves: opening-an-app-while-its-agent-works-uses-that-machine; Unproven (unit test: vam-orchestrator each row, and that a parked run stays parked)
Status: met

**FA-R163** WHEN a run starts while the app is open THE SYSTEM SHALL let a running open finish, save, put the app's machine away and start the run, as after a press today (AP-R25). The run goes before all that wait. No stay holds it up.
Proves: an-agent-starts-work-while-its-app-is-open; Unproven (unit test: vam-orchestrator a run start during a look, with an open and a press waiting)
Status: met

**FA-R164** WHEN only the app's machine is awake in a workspace THE SYSTEM SHALL not treat the workspace as one where an agent works (question 2). Today it does, for up to 5 minutes after a press, and from now on for as long as the app is open. So:

| What | Today | From now on |
|---|---|---|
| A queued message, or a task or report handed over by another agent | Waits until the machine sleeps, or for up to 24 hours and is then dropped | Starts, and the start puts the machine away (AP-R25) |
| Adding a file to the workspace, also to a chat | 409 | The machine is put away first, then the file is stored |
| Changing the version of the workspace's agent | 409 | The same |
| Taking over the changes of an approved background job | Waits | The same |

Putting away waits for a running press or open, and saves the data, as before a run. The workspace's line stays held until the file, the version or the changes are stored, as a run start holds it until its session exists. Else a press in between would start a machine on the old files, and its end would undo the upload. A press or open that waits then runs on the new files. If the machine can't be put away, the answer is the one of today, and nothing is stored.
Proves: a-handed-over-task-starts-while-an-app-is-open; a-file-is-added-while-an-app-is-open; Unproven (unit test: vam-orchestrator each row, a press running meanwhile, a press that comes between putting away and storing, a live run still refuses each)
Status: met

### Staying awake

**FA-R165** WHEN a stay comes THE SYSTEM SHALL check it as FA-R150 says, note the time if the app's machine of this workspace is awake, and answer 204. On a sleeping machine, a run's machine or one that is being put away it does nothing, and the answer is also 204. It never starts a machine, never waits, never goes into the line, and asks the machine nothing.
Proves: an-open-app-stays-awake-and-sleeps-after-it-is-closed; Unproven (unit test: vam-orchestrator each of these machines, a stay while a press runs)
Status: met

**FA-R166** WHEN VAM decides if the app's machine may sleep THE SYSTEM SHALL count presses, opens and stays as use, and end it 5 minutes after the last one, as today (`VAMD_APP_IDLE_SECS`, AP-R26). With a stay every 2 minutes it so sleeps 3 to 5 minutes after the app was closed, plus up to 10 s until VAM looks. An open is over when its answer is ready.
Proves: an-open-app-stays-awake-and-sleeps-after-it-is-closed; Unproven (unit test: vam-orchestrator the newest of the three counts)
Status: met

**FA-R167** WHEN the last press or open on the app's machine is more than 30 minutes ago THE SYSTEM SHALL no longer count stays (question 7). The machine then sleeps within 5 minutes, although the app is still in view. vamd counts this for each machine, in memory: a restart of vamd ends the app's machines anyway. The next open or press wakes it and starts the count anew.
Proves: Unproven (unit test: vam-orchestrator with a set clock: stays at 29 and 31 minutes, a press and an open in between, two apps in one workspace)
Status: met

**FA-R168** WHEN one person sends more than 120 calls of this route a minute for one page, or more than 20 at once, THE SYSTEM SHALL answer 429 `rate_limited` with `Retry-After`. Opens and stays count together. They don't count for the 30 presses, nor the presses for them.
Proves: Unproven (unit test: vam-orchestrator 120 and 121, a press after 120 opens, an open after 30 presses)
Status: met

### When something changes meanwhile

**FA-R169** WHEN something goes wrong around an open THE SYSTEM SHALL do this:

| Case | What happens |
|---|---|
| The core or the machine dies during a look | The open fails and nothing changed |
| It dies during a prepare | The tables are as before or as after, never between (FA-R67). The next open looks again |
| vamd restarts | The open breaks off, and the app's machines end as today. The next open starts one |
| The app or workspace is deleted while the open waits | 404 `page_not_found`, and no machine is started |
| The owner goes back to older data, or deletes the data | The machine is put away first, as today. The next open works on that data |
| The agent may no longer be used while the app is open | The next open or stay answers 403, so the machine sleeps |
| The person closes the app during an open | VAM finishes it |

Proves: opening-an-app-after-going-back-runs-the-change-again; Unproven (unit test: vam-orchestrator an app deleted while an open waits, a dropped connection, an agent taken away)
Status: met

## Tested

| What | Result |
|---|---|
| A copy of today's line (`app_queue.rs`), with FA-R159 and FA-R160 added in about 30 lines | Its 10 tests of today still pass |
| An open that waits behind a running press, then four presses come | The four run first, then the open |
| Five presses behind an open, a sixth, and an open that takes 40 s | Five run, the sixth is refused as full, none runs out of time |
| A press that is slow after an open | The next press's 15 s begin with it, as today |
| A run start during an open, and an open behind a press of over 15 s | The run waits for the open. The open gives up after 15 s |

Only read in code: machines, sleeping, the history, the four rows of FA-R164, Squrell App. Not tried: a real machine.

## Scenarios

All new and `needs: process`, with `org-admin` and `agent-that-builds-apps`. No new stand-in is needed, but
`vam-e2e` gets one step that sends different requests at the same time: `flood` can only repeat one.

| Scenario | What it shows |
|---|---|
| `opening-an-app-wakes-it-and-shows-the-newest-data` | Press, let the machine sleep. Open: 200, `coldStart` true, the row in `page`. Open again: `coldStart` false |
| `opening-an-app-changes-nothing-and-leaves-no-trace` | An agent changes a row by script and its run ends, which adds "agent edit" as today. The open shows the row. The history and the presses are the same before and after the open, and reading the page still shows the last saved screen |
| `opening-a-copy-of-an-app-makes-its-tables` | A copy of a template opens empty. The data page shows "tables_changed" by VAM, and a second open adds nothing |
| `opening-an-app-after-going-back-runs-the-change-again` | Go back to the data before a change, open: old rows, new column. Data page: "went_back", "tables_changed" |
| `opening-an-app-whose-change-fails-says-so-and-keeps-the-data` | The data of `a-change-that-fails-on-older-data-leaves-it-as-it-was`: 422 `app_change_failed`, no new version, and the page still reads |
| `only-the-owner-opens-an-app-and-an-old-app-says-so` | Another member (`org-member`): 403 for an open and a stay. An old app: 404 `not_an_app`, and its button works |
| `a-press-right-after-opening-waits-and-works` | The machine sleeps. An open and a press are sent together: both 200, the press with its row, and only one of them has `coldStart` true. This holds in either order |
| `an-open-app-stays-awake-and-sleeps-after-it-is-closed` | `VAMD_APP_IDLE_SECS` is 10. Stays for 30 s: 204, and the next press has `coldStart` false. Then none for 25 s: true. A stay on the sleeping machine: 204, and it sleeps on |
| `opening-an-app-while-its-agent-works-uses-that-machine` | A run waits for an approval. Open: `coldStart` false. The run then ends well, and its receipt has no line for the open |
| `an-agent-starts-work-while-its-app-is-open` | Open, press, then a message in the chat: the run starts and reads the pressed row. After it an open works |
| `a-handed-over-task-starts-while-an-app-is-open` | The app of the second agent's workspace is awake. The first agent hands over a task: it starts at once and reports back |
| `a-file-is-added-while-an-app-is-open` | Open, add a file: it is stored. The next open shows the same rows |

`an-app-made-of-files-works-on-a-microvm` (KVM) also opens the app, for the look under the real locks and a wake from the snapshot.

## Safety

- An open runs only the published version, under the locks of a look: no network, and the data folder is read-only.
- An open can start machines, so it has its own limits: 56 places, 120 a minute, 30 minutes without a press.
- Read in code: the 64 places limit apps and the making of machine images, but not agents' runs. So no open can keep a run from starting.
- An awake machine holds the workspace. The daily tidying of its data waits until it sleeps, as today after a press.

## Delivery

- Two pull requests into `feat/full-apps`: (1) FA-R164, which also mends today's apps; (2) the line, the clock and the route, with the new step of
  `vam-e2e` and the scenarios.
- Can start when FA2 is in the lane. All about `needs: changes` and `change_failed` needs FA3, with its two scenarios.
- Update `docs/api/openapi.yaml` (the route, its answer, `app_change_failed`), the types made from it, and `AGENTS.md`.
- `VAMD_APP_IDLE_SECS` under 120 lets an open app sleep between two stays. Its note says so.

## Hand-offs

- **FA7, opening**: send an open when an app is opened, when its window comes back into view, after a run in its workspace ended,
  and after going back or deleting data. Never by a clock: that would keep the machine awake for good (FA-R167). While the app is
  open, the older picture must not replace the newer screen after a run (FA-R157).
  Settled in FA7, 2026-12-29: Squrell App reads the page and then opens it, and a read of the version shown keeps the screen. One exception to
  "never by a clock": after the computer slept, the next stay becomes one open.
- **FA7, staying**: send a stay every 2 minutes while the app is in view. A widget on a dashboard sends neither.
- **FA7, answers**: swap the screen only if it differs. When an open fails, keep the last screen with "Not up to date" (design, section 6).
  `page` may be missing, then read the page. `not_an_app` and an unknown route (an older VAM) mean: do as today. An old
  app is known by `/page.json` at the end of its path. The list of allowed calls in the desktop app needs the route, and
  a 204 has no body. `app_change_failed` gets words and "Fix this", because that is how the agent hears the reason (question 8).
- **FA8**: measure an open asleep and awake, a press during a wake, a message and an upload with the app open, and four apps at once. Two ideas if a
  goal is missed: stop a look when a press comes, and end a machine without a new HEAD when it only looked. The second also matters
  for `VAMD_SUSPEND_BETWEEN_RUNS` (off by default): the end of an app's machine moves HEAD, so the kept machine of the last run is
  not used, as after a press today.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | AP-R17 (page-apps) | B | coordinator 2026-12-29 12:09Z | | An open goes last and takes no waiting place; behind an open one more waits, and its 15 s start later (FA-R159, FA-R160) |
| 2026-12-29 | AP-R22, AP-R23 (page-apps) | B | coordinator 2026-12-29 12:09Z | | An open starts a machine only below 56 of the 64 places (FA-R161) |
| 2026-12-29 | AP-R25 (page-apps) | B | coordinator 2026-12-29 12:09Z | | The app's machine is also put away for an upload, a change of the agent's version and an approved background job (FA-R164) |
| 2026-12-29 | AP-R26 (page-apps) | B | coordinator 2026-12-29 12:09Z | | Opens and stays count as use, stays for at most 30 minutes (FA-R166, FA-R167) |
| 2026-12-29 | DS-R220 (data-sets), FA-R76 | B | coordinator 2026-12-29 12:09Z | | An open's prepare saves with cause `tables_changed` or `agent_edit`, by `vam` (FA-R153) |
| 2026-12-29 | FA-R39 | B | coordinator 2026-12-29 12:09Z | | A copy's tables are made by the first open or press, whichever comes first (FA-R153) |
| 2026-12-29 | FA-R42 | B | coordinator 2026-12-29 12:09Z | | For the look of an open vamd waits 2 s longer than the guest, not 10 (FA-R156) |
| 2026-12-29 | FA-R44, FA-R69 | B | coordinator 2026-12-29 12:09Z | | The codes and times also hold for an open, with `app_change_failed` for `change_failed` (FA-R155, FA-R156) |
| 2026-12-30 | FA-R164 | B | coordinator 2026-12-30 02:49Z | | A file for an app's data folder is refused only after the machine was put away, so a refused upload may put the app to sleep. The next open or press wakes it |
| 2026-12-30 | FA-R167 | B | coordinator 2026-12-30 02:49Z | | A machine that an outside action started has no press and no open: its 30 minutes count from its start |
| 2026-12-30 | FA-R151, FA-R152 | B | coordinator 2026-12-30T19:20Z | | The body may have `at`; the look is for one place (FA-R256). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R150 | B | Roshan 2026-12-30 04:20Z | | A moved app needs no agent, and its machine has the node's image and size (TA-R11, TA-R12). From `team-apps/1-own-place.md`. |
| 2026-12-30 | FA-R159 | B | Roshan 2026-12-30 04:20Z | | A press or an open that waits during the move goes on in the new place (TA-R9). From `team-apps/1-own-place.md`. |

FA-R164 changes no requirement: PA-R215 (delegation) and BG-R22 (background jobs) speak of a live task, and the app's machine is none.

## Questions to the owner

All nine are **not in the design**, or differ from it. The coordinator answered yes to each, under Roshan's delegation,
2026-12-29 12:09Z. Only the first touches the route's contract. None touches a locked decision,
a second route or a message to the machine.

1. May the route also give the codes that a press has and the design's list leaves out? They are 400 `input_invalid`,
   404 `page_not_found`, 422 `handler_exit` and `handler_bad_output`, and 503 `storage_unavailable`. `page` may be missing when it can't be
   drawn, and an old app answers `not_an_app`. **Recommended: yes** (FA-R150, FA-R151, FA-R154, FA-R155). One set of codes for both routes is simpler.
2. May an open app no longer count as "the agent is working"? Today an awake app blocks adding a file, also to the chat beside it,
   changing the agent's version, queued messages and handed-over tasks. So far that lasts 5 minutes after a press. With FA6 it would
   last as long as the app is open. **Recommended: yes, needed** (FA-R164). Else the design's "waking never gets in the way" is not true.
3. May an open go last in the line, and give presses one more place and more time when they wait behind it? **Recommended: yes**
   (FA-R159, FA-R160). In today's line an open could make a press fail. The price: on a very busy app an open may answer "busy"
   after 15 s, and you keep the last screen.
4. May an open take longer than 5 s when it must change tables? The design says 5 s, and FA3 gives changes 10 s. It happens only after
   going back, or when the change failed at publishing. An open that makes or repairs the tables takes a look and up to 5 s. **Recommended: yes** (FA-R156). With 5 s, a change that passed its trial could fail here.
5. May the saved picture stay as it is after an open? Then a dashboard can show an older screen than the open app, until the next press.
   Saving it would add a version to the history at each open. **Recommended: yes, leave it** (FA-R157).
6. May an open that repairs a cut-off press add a version, with the words "agent edit" by VAM? The design allows versions only for making
   or changing tables, but also says that the next open repairs. The same version would come today when the machine sleeps.
   In the very rare case that a table
   change was missing too, the entry has the same words and not "Tables changed". **Recommended: yes** (FA-R153). Telling them apart needs a new message from the machine.
7. May an open count as use, for the 5 minutes and for the 30, and not only a press? Else an app that you only read would sleep 5 minutes
   after you come back to it. **Recommended: yes** (FA-R167).
8. When a change to the tables fails at an open, the design says "the agent gets the reason". May that be by your click on "Fix this", as for a
   failed press? VAM would otherwise have to start an agent's run by itself. **Recommended: yes** (hand-off to FA7).
9. May these small rules hold? (a) At most 20 calls of this route at once, and stays count in the 120. (b) An open of a workspace whose run
   waits without a machine answers "busy" at once. (c) VAM gives up on a look 2 s after the machine should have. **Recommended: yes**
   (FA-R168, FA-R162, FA-R156).
| 2026-12-30 | FA-R150, FA-R155 | B | Roshan 2026-12-30 18:53Z | | Colleagues with a level open and stay; 404 without access (TA-R46, TA-R47). From `team-apps/2-levels.md`. |
| 2026-12-30 | FA-R159, FA-R160 | B | Roshan 2026-12-30 18:53Z | | Opens of an app in a place share an answer (TA-R56), and its line takes 30, 4 from one person, with 15 s from joining or from the end of an open (TA-R58). From `team-apps/2-levels.md`. |
