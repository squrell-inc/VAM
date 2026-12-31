---
feature: team-apps
code: TA
lane: feat/team-apps
phase: 1 (size L)
title: The app's own place, an app moves without loss and works there for its owner
status: verified
approved_by: "Roshan, on the card with the six choices, all by name"
approved_at: 2026-12-30T04:20Z
spec_page: https://claude.ai/artifact/G22WR7ZFYaurnfzEkGYFgq
design: "design/team-apps.md (approved by Roshan 2026-12-30), sections 2, 3, 4, 6, 7 and 8"
tracker: .cursor/workstreams/team-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "PUT /v1/pages/{id}/audience"   # new errors, for apps only
  - "GET /v1/pages, GET /v1/pages/{id}"   # `spaceId` is left out for a moved app, question 1
changed_internal_messages: []
changed_requirements: [AR-R3, SL-R19, AP-R13, AP-R22, FA-R43, FA-R46, FA-R150, FA-R159, FA-R30, DB-R17, DS-R251, DS-R326, DS-R417, DS-R616]
id_range: phase 1 uses TA-R1 to TA-R25 (TA-R26 to TA-R39 stay free)
depends_on_specs:
  - full-apps/2-publish-and-press.md, 3-tables-that-change.md (built), 6-open-and-wake.md (approved, not built yet)
  - share-links/1-share-links.md (SL-R17 to SL-R22), page-apps/1-page-apps.md (AP-R11 to AP-R26)
  - data-sets/2 to 5 (the history, deleting, the clean-up, copies and restore)
locked_decisions_relied_on:
  - The published version is what runs. The machine sends back data only, and VAM draws the page.
  - VAM never opens an app's database. The core has no network and reaches only the app's data folder.
  - The core is started for each request.
  - The history of an app's data is kept under the app's name, outside the workspace.
  - No new route in this phase. No new agent tool.
---

# TA1: The app's own place

Notes: code read on `feat/team-apps` `e6f4e9f7`. FA1 to FA3 are in it. FA4 and FA6 are not, so their specs count.

A **workspace** is a Space. An app's **own place** is a hidden workspace that holds one app and nothing else. **Small app**, **old app**,
**press**, **open**, **stay** and the **line** are as in FA2 and FA6. The **old workspace** is the one that the app moved out of, and the
**old folder** is the app's folder there, `apps/<name>/`. A **moved app** lives in its own place. The **step** is the one database commit of TA-R6.

## Intent

When you first share an app, it moves out of your workspace into a place of its own. Its data, history, versions and address stay the
same. It works there for you without an agent. No one else gets in yet: that is phase 2.

## Out of scope

- **Phase 2:** colleagues open and press. Levels, `orgLevel`, `people`, 400 `level_not_allowed`, 403 `level_too_low`. "Shared with you", the notice `app.shared`,
  "anything new?" with `change_no`, one answer for the same screen, and the line of 30 with 4 from one person.
- **Phase 3 and 8:** everything in Squrell App.
- **Phase 4:** `use_app` on a moved app. From the move until phase 4 no agent can read, ask or press it, also not the one that built it. `pin_app` still works, because it changes only the owner's own pins.
- **Phase 5:** publishing to a moved app from any folder, a copy with `use_app`, going back a version, `published_by`, `made_from`, and `try_app` on a linked folder.
- **Phase 6:** `:approvers`, `approver`, `app_values`, `app_told`, `app_events`, the activity list.
- **Phase 7:** passing an app on. **Phase 9:** many people at once, and a real copy and restore on S3 or R2.
- Moving an app back into a workspace, and moving an old app. The design rules out both.

## Allowed routes

None new. `PUT /v1/pages/{id}/audience` keeps its request and its answer. For an app it can also answer:

| Answer | When | In the design |
|---|---|---|
| 400 `old_format` | An old app | yes |
| 409 `app_in_use`, with `runId` when known | An agent works in the workspace | yes |
| 409 `app_busy`, with `Retry-After` | The workspace isn't free after 15 s, for example because of a long press | no, question 2 |
| 503 `app_data_not_saved` | The app's last changes can't be saved | no, question 2 |
| 503 `app_data_unavailable` | The history can't be read, or a delete of the data was cut off and isn't finished (DS-R340) | no, question 2 |
| 503 `storage_unavailable` | A published version can't be read or copied, or VAM's own store fails | no, question 2 |

All of them exist on other page routes, with the same meaning.

## What is stored

| Table | In this phase | |
|---|---|---|
| `spaces` | `app_place_of`, new | As in the design. At most one place for each app |
| `app_copies`, new | `space_id`, `path`, `page_id`, `base_version`, `made_at` | As in the design. Only one row for each moved app: the owner's old folder |

`org_level`, `level` and `change_no` wait for phase 2, `published_by` and `made_from` for phase 5, and `approver`, `app_values`, `app_told` and `app_events` for phase 6.

## Requirements

### Sharing starts the move

**TA-R1** WHEN the owner sends `PUT /v1/pages/{id}/audience` with `users` or `org` for a small app that is still in a workspace THE SYSTEM SHALL move the app into its own place, store the audience in the same step, and answer 200 with today's body only after the step is forced to disk.
Proves: sharing-an-app-moves-it-and-keeps-its-data-and-history
Contract: `PUT /v1/pages/{id}/audience`
Status: met

**TA-R2** WHEN anyone but the owner reads, opens or presses an app THE SYSTEM SHALL answer as for an app that isn't shared, whatever audience is stored, until phase 2.
Proves: none any more: phase 2 ended this requirement, and `2-levels.md` (TA-R43 to TA-R53) says who gets in
Contract: none
Status: ended

**TA-R3** WHEN the owner sends `users` or `org` for an old app THE SYSTEM SHALL answer 400 `old_format`, say that the app must be rebuilt first, and change nothing, while `owner` still works.
Proves: an-old-app-cannot-be-shared
Contract: `PUT /v1/pages/{id}/audience`, 400
Status: met

**TA-R4** WHEN a run in the workspace is going, waits for an answer, is paused, or is just ending THE SYSTEM SHALL refuse the move with 409 `app_in_use` and "Share it when the agent is done", and change nothing.
Proves: an-app-is-not-shared-while-its-agent-works; Unproven (unit test: vam-orchestrator each kind of run, and a run that begins between the look and the step)
Contract: `PUT /v1/pages/{id}/audience`, 409
Status: met

**TA-R5** WHEN one of the cases of `app_busy` or of the three 503 codes in the table above comes up THE SYSTEM SHALL refuse the move with the code of that row and leave the app, its data and its audience as they were.
Proves: Unproven (unit test: vam-orchestrator each row, also with a delete that was cut off; a scenario can't break a disk at the right moment)
Contract: `PUT /v1/pages/{id}/audience`, 409 and 503
Status: met

### The move

**TA-R6** WHEN an app moves THE SYSTEM SHALL, in this order, hold the workspace, put its app's machine away and save the data, force copies of the file lists of all kept versions to disk in the new place, and then in one database commit make the place with an empty agent and no App, give it the page and the data set, link the old folder in `app_copies`, store the audience and remove the old workspace's sleeping machines.
Proves: sharing-an-app-moves-it-and-keeps-its-data-and-history; Unproven (unit test: vam-orchestrator 20 versions, a version that shares pieces with another app, no table but these is changed, and the place still has no agent and no App after a restart)
Status: met

**TA-R7** WHEN VAM is stopped at any moment of a move THE SYSTEM SHALL have the app whole in exactly one of the two places after its next start, still private if it is the old one, remove the lists that the other place has left, and let the owner share it again.
Proves: Unproven (unit test: vam-orchestrator stopped before the lists, between two lists, after the last list, right after the step and halfway through the removal of the old lists; at each point every version of the data and the page is read)
Status: met

**TA-R8** WHEN another change to the app or its workspace comes during a move THE SYSTEM SHALL do one after the other, so that a delete, going back, a run start, an upload, a copy round, a clean-up, the deletion of the workspace or a second share sees the app either before the move or after it.
Proves: Unproven (unit test: vam-orchestrator each pair in both orders, and a caller that hangs up during the move)
Status: met

**TA-R9** WHEN a press or an open waited in the old line during a move THE SYSTEM SHALL carry it out once, in the new place, with the time it has left.
Proves: Unproven (unit test: vam-orchestrator a press and an open held in the line across the step; the old workspace starts no machine and the press is in the history once)
Status: met

### In its own place

**TA-R10** WHEN the owner of a moved app sends `owner`, `users` or `org` THE SYSTEM SHALL change only the audience, also while agents work in the old workspace, and leave the app in its own place.
Proves: a-shared-app-stays-in-its-place-when-sharing-stops
Contract: `PUT /v1/pages/{id}/audience`
Status: met

**TA-R11** WHEN the owner opens, stays in or presses a moved app THE SYSTEM SHALL do it in the app's own place without looking for an agent, so that it works while an agent is busy in the old workspace and after the agent that built the app is gone.
Proves: a-moved-app-works-while-its-old-workspace-is-busy; a-moved-app-works-without-the-agent-that-built-it
Contract: none changed (`agent_not_runnable` can't come for a moved app)
Status: met

**TA-R12** WHEN a machine starts in an app's own place THE SYSTEM SHALL start it from the node's own image in the default size, with no agent, internet, secret or example files, under today's limits for an app's machine: 64 places, 56 for an open, asleep after 5 minutes, 30 presses a minute, and 4 waiting in a line of its own.
Proves: a-moved-app-works-without-the-agent-that-built-it; Unproven (unit test: vam-orchestrator the start of the machine, the limits, and that a full line of the old workspace doesn't matter)
Status: met

**TA-R13** WHEN the owner reads a moved app, its versions, its data history or its address, goes back in the data, deletes the data, pins or unpins it, or shares it as a template THE SYSTEM SHALL answer as before the move, with the same page id, version numbers, history and pins; a copy of the template runs the agent that the page names.
Proves: sharing-an-app-moves-it-and-keeps-its-data-and-history; the-owner-goes-back-in-the-data-of-a-moved-app; Unproven (unit test: vam-orchestrator pins and a copy of a template)
Status: met

**TA-R14** WHEN the owner's page answers show a moved app THE SYSTEM SHALL leave out `spaceId`, as for a viewer, keep `path`, and not list the app under the old workspace's `spaceId` (question 1).
Proves: an-apps-own-place-is-in-no-list
Contract: `GET /v1/pages`, `GET /v1/pages/{id}`; schema `Page`, `spaceId`
Status: met

**TA-R15** WHEN the owner deletes a moved app THE SYSTEM SHALL delete it with its data and history as today, and then its own place and the link of the old folder, also if VAM stops halfway.
Proves: deleting-a-moved-app-leaves-nothing-on-the-disk; Unproven (unit test: vam-orchestrator stopped at each step)
Status: met

### The old workspace

**TA-R16** WHEN an agent publishes an app from the old folder of a moved app THE SYSTEM SHALL refuse it with `page_refused:` and "this app is shared and lives in its own place; publishing to it is not possible yet", store nothing, and never make a second app for that folder (question 3).
Proves: the-owner-publishes-from-the-old-folder (changed by TA-R135: the old folder publishes to the shared app)
Status: met

**TA-R17** WHEN a run starts in the old workspace after the move THE SYSTEM SHALL give it the app's files without the app's data, also when it starts from a save made before the move, and treat a file it writes under the old `data/` as an ordinary file that never reaches the app.
Proves: an-agent-in-the-old-workspace-cannot-change-a-moved-app; Unproven (unit test: vam-orchestrator a start from each kind of save made before the move)
Status: met

**TA-R18** WHEN saves of the old workspace or of its background copies from before the move hold the app's data THE SYSTEM SHALL find them by the link in `app_copies` and remove them as it does for an app that is still there: after 30 days if the history is sound, and in the next clean-up once the owner deletes the data or the app.
Proves: deleting-a-moved-app-leaves-nothing-on-the-disk; Unproven (unit test: vam-orchestrator 30 days, a damaged history, a save made after the move stays, another app at the same path)
Status: met

**TA-R19** WHEN a background job copied the workspace before the move and comes back after it THE SYSTEM SHALL leave the app's data out of the review and of what is applied, as before the move.
Proves: Unproven (unit test: vam-orchestrator a copy made before the move, reviewed and applied after it; the existing scenario applying-a-background-job-leaves-app-data-alone covers an app that didn't move)
Status: met

**TA-R20** WHEN the old workspace is deleted or emptied, by a person or because it was idle, THE SYSTEM SHALL keep the moved app with all its data, history and versions, and remove only the workspace's own files and the app's pointers to old chats, and the link of the old folder once no save with the app's old data is left (TA-R18).
Proves: a-moved-app-outlives-its-old-workspace; Unproven (unit test: vam-orchestrator emptied by a person, emptied because it was idle, and a background copy that outlives the workspace)
Status: met

### Nobody sees or uses the place

**TA-R21** WHEN VAM lists or names workspaces, sessions, or where a page belongs THE SYSTEM SHALL leave out an app's own place, in every place of table A.
Proves: an-apps-own-place-is-in-no-list; Unproven (unit test: vam-orchestrator each row of table A)
Status: met

**TA-R22** WHEN a request, a tool or a stored job names an app's own place to read it, change it or start work in it THE SYSTEM SHALL answer as for a workspace that doesn't exist and start nothing, in every place of table B.
Proves: no-work-can-start-in-an-apps-own-place; Unproven (unit test: vam-orchestrator each row of table B)
Contract: none changed (the 404 of each route)
Status: met

**TA-R23** WHEN the owner refreshes a pin of a moved app THE SYSTEM SHALL answer 422 `not_refreshable` and start no run (question 3).
Proves: a-pin-of-a-moved-app-stays-and-is-not-refreshed-by-an-agent
Contract: `POST /v1/pins/{pin_id}/refresh`, 422 (exists)
Status: met

### Copies and restore

**TA-R24** WHEN VAM copies a moved app to the owner's storage and restores it on an empty machine THE SYSTEM SHALL bring the app back in its own place, hidden and without an agent, by a mark in the workspace part of the app's list (question 4).
Proves: a-moved-app-comes-back-in-its-own-place-after-a-restore; Unproven (unit test: vam-storage a list with and without the mark; vam-orchestrator the next round after the move sends a new list, and the restored place still has no agent and no App after a restart)
Status: met

**TA-R25** WHEN a machine is restored from a copy made before the first share THE SYSTEM SHALL bring the app back private, in its old workspace, with the data of that copy.
Proves: a-copy-from-before-the-first-share-brings-the-app-back-private
Status: met

## Tables for TA-R21 and TA-R22

Found by a search of the code for reads of `spaces` and for starts of a session. Paths are in `crates/vam-orchestrator/src/`.

**A. Lists and names.** The place is not in it.

| Where | Code |
|---|---|
| The list of workspaces | `spaces.rs` `list_spaces` |
| An App's workspaces and their count | `app_spaces.rs`, `app_quota.rs` (the place has no `app_id`) |
| The default workspace of an agent, "me" and the primary agent | `spaces.rs` `default_space_ids`, `find_default_space`; `primary_agent.rs` |
| The list of sessions | `api/mod.rs` `list_sessions` (shows an app's machine today) |
| The workspace of a page or a pin | `api/pages.rs` `page_json`; `pin_app.rs` (several apps with one name) |
| Notices about an app's data: they name the app and no workspace | `notifications.rs` (`space_id`, and `target` of kind `space`) |

**B. Reads, changes and starts.** "Not found".

| Where | Code |
|---|---|
| Read, rename, upgrade a workspace, its threads, files and queue | `api/spaces.rs`, `space_upgrade.rs`, `api/threads.rs`, `api/workspace_files.rs`, `api/queue.rs` |
| List the pages of a workspace: empty, as for an unknown one. It reads `pages.space_id` and never `spaces`, so it needs its own check | `api/pages.rs` `list_pages` with `spaceId` |
| Choose the workspace of the primary agent | `api/me.rs` |
| Start a run or a chat, also by voice, and follow-ups | `api/run_start.rs`, `spaces.rs` `resolve_place`, `routed_space`, `find_child_thread` |
| Start, pause, resume, snapshot or end a session | `api/mod.rs` |
| Save a schedule or a trigger, and fire one | `grants.rs`, `gateway.rs` |
| Hand over a task, ask a colleague, open a chat for one | `delegation.rs`, `delegation/report.rs`, `requests.rs`, `open_thread.rs` |
| Start a background job, read other chats | `background.rs`, `read_threads/answer.rs` |
| Save "Always allow" for a workspace | `saved_choices.rs` |

Only presses, opens, stays, the page and data routes, the clean-up, copies and restore may reach the place.

## Notes for the builder

- `Changes::hold` in `page_data/turn.rs` does the first part of TA-R6: the turn, the save, the refusals and the lock. The move may go on when the caller hangs up, as a delete does.
- Safest for TA-R22: `get_space` answers "not found" for a place, and the few allowed readers use another function. Then a new caller is refused by itself.
- `fill_personal_apps` in `apps.rs` gives an App to each workspace that has an agent and no App, at every start. `restore/switch.rs` `workspace` writes the page's agent into the workspace. So the place must have an empty agent in both paths.
- DS-R235 leaves out app data by the register, which no longer names the old workspace after the move. For TA-R17 a start from an older save needs the link in `app_copies`, and must tell saves from before the move from later ones.
- A restore makes a workspace only from the published files of its apps (DS-R716). So the old folder doesn't come back, and its link isn't needed in the copy.
- `spaces.owner_user_id` can't be empty. The app's owner stands there, and the rest of the code must not show it.
- A new empty workspace gets example files by the words in its label (`manager.rs`), so the place needs a fixed label and no examples.
- `sweep_orphan_manifests` and `page_manifest_in_use` look at the page and not at the workspace. They keep left-over lists for as long as the app lives, so TA-R7 needs its own clean-up. A list that another page of the old workspace still uses stays there.
- `published_since` in `core_press.rs` compares versions only. For TA-R9 it must look at the place too.
- A press takes the agent from the page when the workspace has none (`app_call.rs` `runnable_agent_of`). For TA-R11 the place must be asked first.
- Background jobs and the clean-up know only apps that are now in the workspace. TA-R18 and TA-R19 give them the link too.

## Tested

In the design's test on VAM's own code (`move_probe.rs`): data, history and versions arrive whole, a cut before or after the step, deleting the
old workspace afterwards, and a session in the old workspace that goes on saving into the moved history. That is why TA-R4 is needed.

Only read in code: everything else here. Not tried: a real machine without an agent, a restore, a press that waits across the move.

## Scenarios

All new and `needs: process`, with `org-admin` and `agent-that-builds-apps` unless said otherwise. No new stand-in is needed.

| Scenario | What it shows |
|---|---|
| `sharing-an-app-moves-it-and-keeps-its-data-and-history` | Two versions, three presses, then share with `org-member`: 200. Same address, rows, versions and history. The next press is the next version of the data, and an older one can be read |
| `a-shared-app-is-not-open-to-colleagues-yet` | `org-member` is named: 404 for the page, 403 for a press and an open, nothing under their pages. The same with `org` |
| `an-old-app-cannot-be-shared` | `users` and `org`: 400 `old_format`. The audience is still `owner`, and its button works |
| `an-app-is-not-shared-while-its-agent-works` | A run waits for an approval (`agent-that-builds-apps-with-shell-and-asks`): 409 `app_in_use`. After the approval and the end of the run: 200 |
| `a-shared-app-stays-in-its-place-when-sharing-stops` | Share, press, stop, press, share again while a run waits in the old workspace: 200 each time, and all rows are there |
| `a-moved-app-works-while-its-old-workspace-is-busy` | A run waits for an approval in the old workspace. Open and press: 200, `coldStart` true. The run's receipt has no line for them |
| `a-moved-app-works-without-the-agent-that-built-it` | The owner may no longer run the agent. Another private app of that agent answers 403 `agent_not_runnable`, the moved one 200 |
| `the-owner-goes-back-in-the-data-of-a-moved-app` | Press twice, go back to a version from before the move, open: the old rows. Delete the data, open: empty |
| `an-apps-own-place-is-in-no-list` | After a press in the place: workspaces, sessions and "me" are as before the move. The page has no `spaceId` and isn't listed under the old one |
| `no-work-can-start-in-an-apps-own-place` | The id is read from the node's database: a run, a session, a rename and a file: 404 each. The next press works |
| `a-pin-of-a-moved-app-stays-and-is-not-refreshed-by-an-agent` | The pin from before is there with the newest picture. A refresh: 422, no new run |
| `publishing-from-the-old-folder-of-a-moved-app-is-refused` | The agent changes a file and publishes: refused with the words. Still one app with its version. Another folder publishes as before |
| `an-agent-in-the-old-workspace-cannot-change-a-moved-app` | A script looks for the data and finds none, then writes `data/app.db`. The app shows its own rows |
| `deleting-a-moved-app-leaves-nothing-on-the-disk` | A marker in a press before the move and one after it. Delete the app, then clean-up days: neither is on the node's disk |
| `a-moved-app-outlives-its-old-workspace` | The workspace belongs to a shared App (`org-publisher`, `space-of-app`). Share, then delete it with `appData=delete`: open, press and history work |
| `a-moved-app-comes-back-in-its-own-place-after-a-restore` | With `mock-object-storage`: share, wait for the copy, restore on an empty machine. The app works, and the workspace list has no new entry |
| `a-copy-from-before-the-first-share-brings-the-app-back-private` | With `mock-object-storage`: wait for the copy, turn copies off, share, press, restore on an empty machine. The audience is `owner`, the app is in the old workspace, and the last press is missing |

One new step for `vam-e2e` is needed: read the id of an app's own place from the node's database, because no answer shows it.

Existing scenarios that must stay green: `applying-a-background-job-leaves-app-data-alone`, `a-page-shared-with-named-people-reads-for-them-only`, `an-org-page-reads-for-every-active-member`,
`an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it`, `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it`.

## Safety

- An audience that was stored on an app before this phase opens nothing and moves nothing. The owner has to choose people again.
- Until phase 2 a named person gets nothing and hears nothing, so a mistake in this phase can't show an app to anybody.
- The machine in the place gets the published files of one request and the app's data, and nothing of the owner's workspace.

## Delivery

- Three pull requests into `feat/team-apps`: (1) the hidden place, tables A and B, and a press without an agent; (2) the move, the old workspace and deleting; (3) copies and restore.
- Can start with (1) now. The parts about an open need FA6 in the lane.
- Update `docs/api/openapi.yaml` (the errors, `spaceId`), the types made from it, and `AGENTS.md`.
- Nothing is released before the lane's phases 2 to 5: until then a moved app can't be changed or used by an agent.

## Hand-offs

- **Phase 2:** let someone in only if the app is in its own place and the person has a level, so an older stored audience stays closed. A row that this phase stored has no level.
- **Phase 2:** the order of the errors stays: owner, body, `org_sharing_off`, `old_format`, then the move.
- **Phase 3:** `spaceId` is missing for the owner too, so "Fix this", "Change this" and the chat beside the app need another source. The words for `app_in_use` and `old_format`. The delete window of a workspace says that unpublished edits are lost.
- **Phase 5:** the owner's old folder has its row in `app_copies`, with the version of the move as `base_version`. It replaces the refusal of TA-R16.
- **Phase 5:** an app restored without its published files can be opened again only when publishing to a shared app works. A restore brings no link, so the old folder can then publish an app of its own.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | AR-R3 (app-repairs), SL-R19 (share-links) | B | Roshan 2026-12-30 04:20Z | | Sharing a small app moves it first, and an old app is refused (TA-R1, TA-R3) |
| 2026-12-30 | AP-R13, AP-R22, FA-R43, FA-R150 | B | Roshan 2026-12-30 04:20Z | | A moved app needs no agent, and its machine has the node's image and size (TA-R11, TA-R12) |
| 2026-12-30 | FA-R46, FA-R159 | B | Roshan 2026-12-30 04:20Z | | A press or an open that waits during the move goes on in the new place (TA-R9) |
| 2026-12-30 | FA-R30 | B | Roshan 2026-12-30 04:20Z | | The old folder of a moved app can't publish (TA-R16) |
| 2026-12-30 | DB-R17 (artifacts-dashboard) | B | Roshan 2026-12-30 04:20Z | | A pin of a moved app starts no run (TA-R23) |
| 2026-12-30 | DS-R251, DS-R326, DS-R417 (data-sets) | B | Roshan 2026-12-30 04:20Z | | The old workspace and its copies are also searched for the data of an app that moved out (TA-R18) |
| 2026-12-30 | DS-R616 (data-sets) | B | Roshan 2026-12-30 04:20Z | | The list has the mark of an app's own place (TA-R24) |
| 2026-12-30 | TA-R18, TA-R20 | A | | | Found in the build: idle deletion keeps the old workspace while the moved app's history is unsound or a delete of it is unfinished. A person's delete goes ahead without an extra warning (Roshan 2026-12-30 08:44Z) |
| 2026-12-30 | TA-R8, TA-R9 | A | | | Found in the build: an agent's press that meets a move answers 409 `app_changed`, and an outside action confirmed after a move ends `page_gone` |
| 2026-12-30 | TA-R5 | A | | | Found in the build: 503 `app_data_unavailable` also has the reasons `not_moved`, `move_failed` and `overlap` |
| 2026-12-30 | TA-R21 | A | | | Found in the build: the audit events of an app's data leave out `workspaceId` for a place |
| 2026-12-31 | TA-R8, TA-R14 | B | coordinator for Roshan | | An agent finds a moved app by its old folder and by its page id (team-apps TA-R102) |
| 2026-12-30 | TA-R16 | B | coordinator for Roshan | | The old folder publishes to the shared app (team-apps TA-R135) |

The build adds the same row to the other spec, in the pull request that makes the change.

## Questions to the owner

Answered by Roshan on 2026-12-30 04:20Z: the recommended answer to all six.

1. **What does your page answer say as `spaceId` after the move?** The design doesn't say. **Recommended:** leave it out, as for a viewer. The other way is the hidden id, which then answers "not found" everywhere.
2. **May sharing also answer "busy" and "the data can't be saved or read"?** The design lists only `app_in_use` and `old_format`. **Recommended: yes**, with the codes that deleting data already has. Else a move with unsaved data would have to go on, or fail without a reason.
3. **May two things that need an agent stop from the move until later phases?** Publishing from the old folder comes back in phase 5. "Refresh" on a pin, which asks an agent to publish again, stops too; phase 3 decides about pins of shared apps. **Recommended: yes**, both with a clear refusal. Without it, a publish would make a second, private app with the same name.
4. **May the list in the copies get one more optional field, the mark of an app's own place?** **Recommended: yes.** Else a restore makes a visible workspace with an agent out of it.
5. **A machine that sleeps between two runs, with no run waiting: does it stop a share?** The design refuses only while an agent works or waits. **Recommended: no.** VAM throws the sleeping machine away, as when data is deleted, so it can't wake up and save into the moved data. The next message starts a little slower.
6. **An app in a workspace that a shared App made for one of its users: may it move too?** The design doesn't name this case. **Recommended: yes, like any other.** The App's idle limit, its deletion and its switching off then no longer reach the app. The other way is to refuse, which needs a new error code.
