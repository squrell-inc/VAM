---
feature: data-sets
code: DS (DS3 uses DS-R300 to DS-R399)
lane: feat/data-sets
phase: DS3
title: History and going back
status: shipped   # the firecracker scenario runs first in the release PR
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator on 2026-12-24 20:18Z, with the recommended answers and all 15 items of "Beyond the design", under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T20:18:30Z
design: https://claude.ai/artifact/GaqZKrjPmamacFXwAtWtUy (sections 2 to 8, phase DS3); repo copy design/data-sets.md
owner_page: https://claude.ai/artifact/PnLNS73qBqbePdpEFa92Dv
tracker: .cursor/workstreams/data-sets.md
repos:
  - VAM           # vam-storage, vam-orchestrator, vam-e2e, e2e/, docs/, sdk/typescript (generated types)
new_routes:       # all three are in the approved design, section 4
  - GET /v1/pages/{id}/data
  - POST /v1/pages/{id}/data/restore
  - DELETE /v1/pages/{id}/data
changed_routes:
  - GET /v1/pages/{id}           # new option `dataVersion` (design)
  - DELETE /v1/pages/{id}        # deletes the app's data too (design); new refusals 409 and 503 (beyond the design)
  - GET /v1/notifications        # new kind `app_data.not_saved` (design)
depends_on_specs:
  - 1-history-file.md (DS1): DS-R12, R13, R17 to R20, R24, R25, R28.
  - 2-data-moves-in.md (DS2): the register, the move, DS-R202 to R204, R210, R211, R224, R226, R228, R240, R250 to R253, R260.
  - spec/features/page-apps, spec/features/share-links: how a page is read and who may read it.
locked_decisions_relied_on:
  - Only the owner sees the history, looks and goes back. The owner or an admin deletes. Agents and App keys can do none of it (design section 5).
  - Going back adds a version. It never removes one, and it changes the data, not the app (design sections 2 and 6).
  - VAM never starts the app with empty data because something is broken (design section 6). Only a delete that a person asked for empties it.
  - DS2 is not released without this phase's delete.
---

# DS3: History and going back

Line numbers are VAM `61eb8b6`. Planned tests are in crate `vam-orchestrator` (`src/`) unless marked (storage).
"History", "register" and "HEAD" mean what they mean in DS2. "Empty" means a version with no files.

## Intent

The owner of an app can list the versions of its data, look at one, and go back to it. The owner or an admin can delete the data,
and then it is gone at once from every place this phase owns. If a save fails, the owner hears about it.

## Out of scope

- Thinning, the 2 GB cap, and cleaning older leftovers (list in the hand-off): DS4.
- Everything about deleting a workspace, with `appData=keep|delete`: DS4.
- The screens in Squrell App, buttons that are off while looking, and the warning that the app has changed since: DS5.
- What an agent already read from the data and wrote into a chat, a receipt or another file. It stays there, as the design says for chats.
- Repairing a damaged history. Going back for single rows. A list of all app data for admins.
- Showing which version a "went back" came from. The history file has no field for it.

## Route shapes (settled, DS5 builds on them)

All need scope `runs:write`, as `GET /v1/pages/{id}` does. Times are RFC 3339 in UTC. An error body is
`{code, message, retryable, errorCode}`, as on `/calls`.

**`GET /v1/pages/{id}/data?pageSize=50&pageToken=`** answers 200:

```json
{
  "state": "safe",
  "stateReason": null,
  "stateSince": "2026-12-24T18:02:11Z",
  "currentVersion": 128,
  "sizeBytes": 10485760,
  "historyBytes": 33554432,
  "versions": [
    { "version": 128, "createdAt": "2026-12-24T18:02:11Z", "cause": "press",
      "by": { "kind": "user", "userId": "u_1", "displayName": "Roshan" },
      "action": "add", "pageVersion": 7, "sizeBytes": 10485760 }
  ],
  "pagination": { "nextPageToken": "" }
}
```

| Field | Values |
|---|---|
| `state` | `safe`, `not_saved`, `unreadable` |
| `stateReason` | Null when `safe`. Else `over_bytes`, `over_entries`, `timeout`, `read_failed`, `disk_full`, `version_moved`, `folder_missing`, `damaged`, `newer_format`, `history_missing`. A client treats an unknown one as no reason |
| `currentVersion` | The newest version, the one the app uses. Null only when `unreadable` |
| `sizeBytes` (top) | Size of the newest version's files. `historyBytes` is the history file on disk |
| `cause` | `press`, `failed_press`, `agent_edit`, `went_back`, `moved_in`, `new_app`, `emptied`, `tables_changed` |
| `by.kind` | `user` with `userId` and `displayName`; `agent` with `runId`; `vam` |
| `action` | The button's name in `page.json`, for a press; else null |
| `pageVersion` | The app version then in use, or null. Compare it with the page's `currentVersion` for the warning |

**`GET /v1/pages/{id}?dataVersion=90`** answers today's body, drawn with version 90, plus
`"data": { "version": 90, "createdAt": "...", "cause": "press", "hasPicture": true }`. `hasPicture` false means that version
holds no page picture, so the page shows its empty state although there is data. Without the option the body is as today.

**`POST /v1/pages/{id}/data/restore`** with `{"version": 90}` answers 200 `{"version": 129, "restoredFrom": 90, "changed": true}`.
`changed` is false, and `version` is the newest one, when the data already equals version 90.

**`DELETE /v1/pages/{id}/data`** answers 204 with no body.

| Status | `errorCode` | When | Routes |
|---|---|---|---|
| 400 | `input_invalid` | `version` or `dataVersion` is not a whole number from 1 | restore, look |
| 404 | `page_not_found` | No such page, not yours, or an app with no data folder and no data | all |
| 404 | `data_version_gone` | That version isn't kept | restore, look |
| 409 | `app_in_use` | An agent works in the workspace, or its run is paused, waits to be resumed or is just ending. `message` says which and what to do, with `runId` (DS-R344) | restore, both deletes |
| 409 | `app_busy` | Next in line for 15 seconds and a press or the daily job didn't finish, four others already wait, or the app's machine couldn't be stopped. `retryable` true, `Retry-After: 10`. (`/calls` uses 429 for its own `app_busy`; 409 is the design's) | restore, both deletes |
| 503 | `app_data_unavailable` with `reason` | The data can't be read: `unreadable`, `newer_format`, `move_failed`, `overlap` (DS2), `not_moved`: it still waits for its move, or `deleting`: a delete was cut off and is being finished | list only for the last four, look, restore; both deletes only for `overlap`; `/calls` also for `deleting` |
| 503 | `app_data_not_saved` with `reason` | The disk refused the write, or, for restore only, the machine's last changes couldn't be saved | restore, both deletes |

## The order of the two dangerous steps

| Step | Go back | Delete data, delete app |
|---|---|---|
| 1 | Check the caller, the page and that the version is kept | Check the caller and the page |
| 2 | Take the workspace's turn (`app_queue.rs`), refuse if in use, end an idle app machine as today, take the write lock (DS-R260), look at "in use" again | The same |
| 3 | Check version 90 and the newest one whole. Damaged: 503. Already equal: answer, nothing is cleared | Drop the workspace's sleeping machines |
| 4 | Clear the picture and stored answers, forced to disk | The same, and in the same step **write the mark** (below) as `started`, forced to disk |
| 5 | **One commit in the history file: version 129 with the blocks of 90** | **One commit in the history file: all versions out, an empty one in** |
| 6 | | Remove set-aside files and unfinished work. Delete app: page row and register row go in one step, forced to disk, then the history file |
| 7 | Set `safe`, write the audit record | The same, set the mark to `done`, empty the database's log |

**Going back** happens at step 5. A cut before it leaves the data as it was, and the picture is drawn again from the history (DS-R253).
**A delete** counts from step 4. A cut after it is finished at the next start of VAM, before the app can be used (DS-R340).

**The mark** is a row in the table `data_removals`, agreed with DS4: workspace id, page id, data folder, kind (`data` or `app`), state (`started` or `done`),
who, as admin or not, time, the number of failed tries, the time of the last notice, and `older_folders`: earlier data folder names from the page's versions, read before those versions go. DS4 uses them only to find
old copies; they block nothing. DS4 adds kinds of its own, `workspace` and `emptied`; DS-R334 and DS-R340 look only at `data` and `app`. Whichever of DS3 and DS4 is built first makes the table. DS3 writes it and finishes `started` ones. DS4 cleans up after `done` ones and removes the row when nothing is left.

## Requirements

### List

**DS-R300** WHEN the owner asks for an app's data THE SYSTEM SHALL answer the state, sizes and versions in the shape above, newest first, 50 at a time, without starting a machine or reading a block.
Proves: api::page_data::tests::the_list_has_every_field_of_the_contract; an-owner-lists-the-versions-of-an-apps-data
Contract: GET /v1/pages/{id}/data, 200
Status: met

**DS-R301** WHEN versions are added or thinned between two pages of the list THE SYSTEM SHALL neither repeat nor skip a version that is still kept, because the token names the last number shown.
Proves: api::page_data::tests::paging_is_stable_while_versions_come_and_go
Status: met

**DS-R302** WHEN a version came from a press THE SYSTEM SHALL name the button from the press's row, only if that press was made on this app, and call the cause `failed_press` when that press did not end `ok`; when the row is gone, or the press was another app's in the same workspace, it SHALL answer `press` with `action` null.
Proves: api::page_data::tests::a_press_is_named_and_a_failed_one_is_labelled; api::page_data::tests::another_apps_button_is_never_named; an-owner-lists-the-versions-of-an-apps-data
Contract: GET /v1/pages/{id}/data, 200
Status: met

**DS-R303** WHEN a version has cause "new app" and a number above 1 THE SYSTEM SHALL call it `emptied`, and name who deleted the data.
Proves: api::page_data::tests::an_emptied_version_is_not_called_a_new_app
Contract: GET /v1/pages/{id}/data, 200
Status: met

**DS-R304** WHEN the history can't be opened, or the row says `unreadable` because a save or read found damage, THE SYSTEM SHALL still answer 200 with state `unreadable`, its reason, and the versions if they can be listed, else none; it SHALL not answer `safe` for a file it can't open, whatever the row says.
Proves: api::page_data::tests::a_damaged_history_lists_what_it_can; an-app-with-damaged-data-can-be-emptied
Contract: GET /v1/pages/{id}/data, 200
Status: met

**DS-R305** WHEN an app has a data folder but no row yet THE SYSTEM SHALL answer list, look and restore with 503 `app_data_unavailable` and reason `not_moved`, `move_failed` or `overlap`, never with an empty list.
Proves: api::page_data::tests::an_app_that_is_not_moved_yet_is_not_shown_as_empty
Contract: GET /v1/pages/{id}/data, 503; GET /v1/pages/{id}, 503; POST /v1/pages/{id}/data/restore, 503
Status: met

**DS-R341** WHEN a request has a `version`, `dataVersion`, `pageSize` or `pageToken` that isn't valid THE SYSTEM SHALL answer 400 and change nothing, with sizes and tokens as on the other lists; and an app that never had data SHALL answer 404 `page_not_found` on all three routes.
Proves: api::page_data::tests::bad_requests_and_apps_without_data_are_refused
Contract: GET /v1/pages/{id}/data, 400 and 404; POST /v1/pages/{id}/data/restore, 400 and 404; DELETE /v1/pages/{id}/data, 404; GET /v1/pages/{id}, 400
Status: met

### Who may

**DS-R306** WHEN someone other than the owner asks to list, look or go back, an org admin or a reader of a shared page included, THE SYSTEM SHALL answer the same 404 as for a page that doesn't exist.
Proves: only-the-owner-sees-app-data-and-an-admin-can-delete-it
Contract: GET /v1/pages/{id}/data, 404; GET /v1/pages/{id}, 404; POST /v1/pages/{id}/data/restore, 404
Status: met

**DS-R307** WHEN data is deleted by someone who is neither the owner nor a holder of `users:admin` THE SYSTEM SHALL answer 404, and an admin SHALL get 204 and see nothing of the data, neither in the answer nor in an error.
Proves: only-the-owner-sees-app-data-and-an-admin-can-delete-it
Contract: DELETE /v1/pages/{id}/data, 204 and 404
Status: met

**DS-R308** WHEN an App key calls any of the three routes THE SYSTEM SHALL refuse with 403 before the page is looked up, and no tool for agents SHALL reach them.
Proves: api::auth::tests::app_keys_cannot_reach_app_data; host_tools::tests::no_tool_lists_restores_or_deletes_app_data
Contract: GET /v1/pages/{id}/data, 403; POST /v1/pages/{id}/data/restore, 403; DELETE /v1/pages/{id}/data, 403
Status: met

### Look

**DS-R309** WHEN the owner opens a page with `dataVersion` THE SYSTEM SHALL draw the app version asked for (`version`, else the current one) with the picture file of that data version, and add `data` to the answer, starting no machine and changing nothing: no version, no stored picture, no state.
Proves: page_publish::tests::a_look_draws_the_old_picture_and_stores_nothing; an-owner-looks-at-older-app-data-and-nothing-changes
Contract: GET /v1/pages/{id}, 200
Status: met

**DS-R310** WHEN a machine is live, or a press's answer is kept, THE SYSTEM SHALL still draw a look only from the version asked for.
Proves: page_publish::tests::a_look_never_shows_the_newest_answer
Contract: GET /v1/pages/{id}, 200
Status: met

**DS-R311** WHEN that version has no picture file, or one that isn't a JSON object within its limit, THE SYSTEM SHALL draw the empty state with `hasPicture` false, never another version's picture.
Proves: page_publish::tests::a_version_without_a_picture_says_so
Contract: GET /v1/pages/{id}, 200
Status: met

**DS-R312** WHEN `dataVersion` names a version that isn't kept THE SYSTEM SHALL answer 404 `data_version_gone`; when that version is damaged, 503 `app_data_unavailable`, reason `unreadable`; when the page is not an app with data, 404 `page_not_found`.
Proves: api::pages::tests::a_look_at_a_gone_or_damaged_version_is_refused
Contract: GET /v1/pages/{id}, 404 and 503
Status: met

### Go back

**DS-R313** WHEN the owner goes back to a kept version THE SYSTEM SHALL add one version with exactly that version's names, bytes and rights, cause "went back", who, and the current app version, store no block again, keep every other version, and answer the new number only when it is on disk.
Proves: history_file::tests::going_back_adds_the_old_files_and_no_blocks (storage); an-owner-goes-back-to-older-app-data
Contract: POST /v1/pages/{id}/data/restore, 200
Status: met

**DS-R314** WHEN the data already equals the version asked for THE SYSTEM SHALL add nothing and answer 200 with `changed` false, so a repeated request does no harm.
Proves: history_file::tests::going_back_to_the_same_data_adds_nothing (storage); api::page_data::tests::a_repeated_restore_answers_the_same_version
Contract: POST /v1/pages/{id}/data/restore, 200
Status: met

**DS-R315** WHEN any row or block of the version asked for, or of the newest one, is missing or wrong THE SYSTEM SHALL answer 503 `app_data_unavailable` and add nothing.
Proves: history_file::tests::going_back_to_or_over_a_damaged_version_is_refused (storage)
Contract: POST /v1/pages/{id}/data/restore, 503
Status: met

**DS-R342** WHEN the version asked for isn't kept THE SYSTEM SHALL answer 404 `data_version_gone`, and when the disk refuses the new version 503 `app_data_not_saved`; in both cases, and in DS-R314 and R315, the versions, the picture and the stored answers SHALL be as before, except that a refused write may cost the stored answers and picture, which are drawn again from the history.
Proves: page_data::tests::a_refused_restore_changes_no_data; page_data::tests::a_full_disk_leaves_the_newest_version
Contract: POST /v1/pages/{id}/data/restore, 404 and 503
Status: met

**DS-R316** WHEN the app's machine is idle but still running THE SYSTEM SHALL first end it as DS-R230 does, so its unsaved changes become a version of their own; if those can't be saved it SHALL answer 503 `app_data_not_saved` and not go back, and the next request, with the machine gone, SHALL go back over the last saved version.
Proves: page_data::tests::unsaved_changes_become_a_version_before_going_back; page_data::tests::a_failed_last_save_stops_the_first_try_only
Contract: POST /v1/pages/{id}/data/restore, 503
Status: met

**DS-R317** WHEN going back has worked THE SYSTEM SHALL show and use only that data from then on: the next page open, press and agent run get it, a sleeping machine with other data isn't woken (DS-R240), and the picture and the answers of earlier presses are gone, also when the version has no picture.
Proves: page_data::tests::nothing_shows_data_from_before_going_back; an-owner-goes-back-to-older-app-data; going-back-does-not-wake-an-older-machine (firecracker)
Contract: POST /v1/pages/{id}/data/restore, 200
Status: met

**DS-R318** WHEN a press is sent again with the key of a press whose stored answer was cleared THE SYSTEM SHALL answer 409 `idempotency_conflict`, as for an expired answer today, and not run it again.
Proves: app_call::tests::a_cleared_answer_is_never_run_again
Contract: POST /v1/pages/{pageId}/calls, 409 (as today)
Status: met

### In use, busy, cut off

**DS-R344** WHEN going back or a delete is refused with `app_in_use` THE SYSTEM SHALL say in `message`, in plain words, that an agent is working in this workspace, or that its run is paused, and what to do: wait until it has finished, or stop that run, then try again. It SHALL add `runId` when the caller may see that run, and none for an admin who doesn't own it.
Proves: page_data::tests::a_refusal_says_why_and_what_to_do (a running, a paused and a just-ending run; owner and admin); going-back-is-refused-while-an-agent-works; deleting-an-app-deletes-its-data
Contract: POST /v1/pages/{id}/data/restore, 409; DELETE /v1/pages/{id}/data, 409; DELETE /v1/pages/{id}, 409
Status: met

**DS-R319** WHEN a run in the workspace is queued, starting, running, paused or waiting to be resumed, holds a reservation, or has ended but its machine or files are not settled yet, THE SYSTEM SHALL refuse going back and both deletes with 409 `app_in_use`, and change nothing; a run that is just ending SHALL get 15 seconds first, as for a press (`settled_live_session`). A machine that sleeps between runs, and a background agent on its own copy, SHALL not count.
Proves: page_data::tests::every_kind_of_live_run_refuses (one case per state, with `space_blocked_in`, `holding_run_on` and an unsettled end); going-back-is-refused-while-an-agent-works
Contract: POST /v1/pages/{id}/data/restore, 409; DELETE /v1/pages/{id}/data, 409; DELETE /v1/pages/{id}, 409
Status: met

**DS-R320** WHEN a press runs THE SYSTEM SHALL let it finish first, and answer 409 `app_busy` by the rules of the press line (`app_queue.rs`: 15 seconds once next in line, at once when four wait); a press that comes meanwhile SHALL wait in the same line, a run that starts SHALL wait as it does for a press today, and both SHALL get the new data.
Proves: page_data::tests::a_press_and_a_restore_go_one_after_the_other; page_data::tests::a_run_that_starts_meanwhile_gets_the_new_data
Contract: POST /v1/pages/{id}/data/restore, 409; DELETE /v1/pages/{id}/data, 409
Status: met

**DS-R321** WHEN the caller hangs up THE SYSTEM SHALL finish what has begun; the write lock of a restore or delete that still runs SHALL not be taken by a start (`reclaim_stale_workspace_lock`), and one left by a crash SHALL be cleared, both as DS-R260 does for the daily job.
Proves: page_data::tests::a_caller_that_hangs_up_leaves_a_whole_result; page_data::tests::a_start_never_takes_the_lock_of_a_running_restore
Status: met

**DS-R322** WHEN VAM is killed at any moment of going back THE SYSTEM SHALL, at the next start, have the data either as before or gone back, with every version of before still kept.
Proves: a_killed_restore_or_delete_is_whole (tests/data_change_kill.rs)
Unproven: a real power cut. The order and the calls that force to disk are checked, not the disk.
Status: met

### Delete the data

**DS-R323** WHEN data is deleted THE SYSTEM SHALL take out every version and add one empty version with the next number, cause "new app" and who deleted it, in one commit of the history file, so that no bytes or file names of the app's data stay in the file or its journal and no machine from before can match the new number.
Proves: history_file::tests::emptying_leaves_no_byte_and_the_next_number (storage); deleted-app-data-is-gone-and-the-app-starts-empty
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R324** WHEN the history is damaged, missing or of a newer format, or that commit fails as damaged or for want of disk space, THE SYSTEM SHALL delete all the same: build a new small history with one empty version, remove the old journal, and put the new file in the old one's place in one step. Its number SHALL be one above the highest that can still be read, and at least 2; no session or sleeping machine that held an older one is left by then (DS-R319, step 3).
Proves: history_file::tests::a_damaged_history_is_replaced_in_one_step (storage; an unreadable file, and one with a flipped byte in a block); page_data::tests::a_full_disk_does_not_stop_a_delete; an-app-with-damaged-data-can-be-emptied
Contract: DELETE /v1/pages/{id}/data, 204 and 503
Status: met

**DS-R325** WHEN the data of an app without a row is deleted (not moved yet, or its move failed) THE SYSTEM SHALL make its row and a history with one empty version, number 2, without copying the old data, and take the folder out of HEAD, forced to disk in the order of DS-R208.
Proves: page_data::tests::deleting_unmoved_data_never_copies_it_first
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R343** WHEN two apps' data folders overlap (DS-R204) THE SYSTEM SHALL refuse to delete the data of either with 503 `app_data_unavailable`, reason `overlap`, because the older app's history also holds files of the newer one, until one of them is published with another folder or deleted.
Proves: page_data::tests::overlapping_apps_never_lose_each_others_files
Contract: DELETE /v1/pages/{id}/data, 503
Status: met

**DS-R326** WHEN data is deleted THE SYSTEM SHALL also remove, before it answers, this app's `data-sets/<id>.aside-*` files and unfinished work, its picture, its stored answers and the kept error text of its presses, and the workspace's sleeping machines, so that none of them can be read or woken again. Changes the app's machine had not saved go too: a last save that fails SHALL not stop a delete.
Proves: page_data::tests::a_delete_reaches_every_place_this_phase_owns; page_data::tests::a_failed_last_save_does_not_stop_a_delete; deleted-app-data-is-gone-and-the-app-starts-empty
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R327** WHEN the picture and answers are removed THE SYSTEM SHALL overwrite their bytes in VAM's database and empty its log file before it answers. The one exception: if another reader holds the log, it SHALL answer, and empty the log at the next sweep; until then nothing in VAM can read those bytes.
Proves: page_data::tests::no_byte_of_deleted_data_is_in_vams_database (searches the database, its log and `data-sets/` for marks put in the data, a file name, the picture, an answer and an error text)
Unproven: bytes that VAM's database freed before this release. They go when SQLite uses the space again.
Status: met

**DS-R328** WHEN data was deleted THE SYSTEM SHALL keep the app, its page, versions, pins and readers, and let the next press start with an empty data folder and state `safe`.
Proves: deleted-app-data-is-gone-and-the-app-starts-empty
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R329** WHEN data is deleted again THE SYSTEM SHALL answer 204 and add no version only if the history holds nothing but one empty version; if the newest version is empty and older ones aren't, it SHALL delete as in DS-R323.
Proves: page_data::tests::deleting_twice_is_fine; page_data::tests::an_empty_newest_version_does_not_save_the_older_ones
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R330** WHEN data is deleted while an outside action of the app waits for a person's confirm or approval THE SYSTEM SHALL cancel that action and forget its values, so a later yes sends nothing; going back SHALL leave it, because the person sees its exact text before saying yes.
Proves: page_data::tests::a_waiting_outside_action_is_cancelled_by_a_delete
Contract: DELETE /v1/pages/{id}/data, 204
Status: met

**DS-R340** WHEN VAM finds a mark in state `started` at its start THE SYSTEM SHALL finish that delete from step 5 before the workspace starts a machine, and until it is done refuse the app's presses, list, look and going back with 503 `app_data_unavailable`, reason `deleting`; if finishing fails it SHALL raise the mark's number of failed tries and try again at least once an hour (as DS-R445) and at the next request to delete. After three, DS4 tells the owner and the admins (DS-R445); this phase sends nothing itself. When a delete fails without a crash and nothing was emptied, it SHALL take the mark back and answer 503.
Proves: a_killed_restore_or_delete_is_whole (tests/data_change_kill.rs); page_data::tests::a_cut_off_delete_never_touches_newer_data; page_data::tests::a_failed_delete_takes_its_mark_back; page_data::tests::each_failed_finish_is_counted
Contract: POST /v1/pages/{pageId}/calls, 503; GET /v1/pages/{id}/data, 503
Status: met

### Delete the app

**DS-R331** WHEN the owner deletes an app that has a row, or a data folder in HEAD, THE SYSTEM SHALL empty its data first (DS-R323 to R327) and then remove page, register row and history file, and answer 204 only when all of it is done. The work SHALL be one function that takes a page id and who asked and can run twice, so DS4 can call it without the route, also when the caller already holds the workspace's turn and write lock and has checked that it isn't in use: then the function SHALL use those and take and release none itself.
Proves: page_data::tests::an_app_goes_after_its_data; page_data::tests::an_app_is_deleted_under_the_callers_locks; page_data::tests::the_mark_names_older_folders; page_data::tests::deleting_an_app_twice_is_fine; deleting-an-app-deletes-its-data
Contract: DELETE /v1/pages/{id}, 204
Status: met

**DS-R332** WHEN such an app is deleted while its workspace is in use or busy THE SYSTEM SHALL refuse with 409 `app_in_use` or `app_busy` and delete nothing, because the running machine would put the data back when it ends.
Proves: deleting-an-app-deletes-its-data
Contract: DELETE /v1/pages/{id}, 409
Status: met

**DS-R333** WHEN a page without app data is deleted THE SYSTEM SHALL do exactly what it does today, also while an agent works. Of two overlapping apps (DS-R204) the newer one SHALL go like that too, and its files stay where they are; the older one SHALL be refused as in DS-R343 while the newer one exists.
Proves: page_data::tests::a_page_without_data_is_deleted_as_before; deleting-a-page-removes-its-versions
Contract: DELETE /v1/pages/{id}, 204 and 503
Status: met

**DS-R334** WHEN an app was deleted THE SYSTEM SHALL keep its data folder out of HEAD and turn manifests wherever DS-R235 and R251 do so by the register, now by the mark's data folder too (never by its `older_folders`), also in a review or apply of a background copy made before; the mark counts until DS4 removes it or an app is published with that folder again, and that app SHALL start only from files written after the delete.
Proves: page_data::tests::no_head_writer_brings_back_a_deleted_apps_data (one case per writer); background::tests::apply_never_brings_back_a_deleted_apps_data; deleting-an-app-deletes-its-data
Status: met

### The notice

**DS-R335** WHEN a save fails and the state becomes or stays `not_saved` THE SYSTEM SHALL write one notice `app_data.not_saved`, severity `warn`, to the app's owner, unless that app had one in the last 24 hours, whether or not it was read or cleared.
Proves: notifications::tests::one_not_saved_notice_per_app_and_day; a-failed-save-tells-the-owner-once
Status: met

**DS-R336** WHEN an app's history is found unreadable THE SYSTEM SHALL use the same notice and the same limit, with a text that says its buttons are off and that an admin should look at the node.
Proves: notifications::tests::unreadable_data_uses_the_same_notice
Status: met

**DS-R337** WHEN the state becomes `safe`, or the data or app is deleted, THE SYSTEM SHALL resolve the open notice, with reason `saved` or `deleted`.
Proves: notifications::tests::a_good_save_clears_the_notice; a-failed-save-tells-the-owner-once
Status: met

**DS-R338** WHEN the notice is written THE SYSTEM SHALL use VAM's own words, the agent's name and the page id (`action.target` `{kind: "page", id}`), never the app's title, a file name or a byte of its data; a notice that can't be written SHALL not fail the save or the press.
Proves: notifications::tests::the_notice_holds_no_app_text; notifications::tests::a_failed_notice_never_fails_a_press
Status: met

### The record

**DS-R339** WHEN data was restored or deleted THE SYSTEM SHALL write `app_data.restored` or `app_data.deleted` to the audit log with page id, workspace id, folder, who, whether as admin, the version numbers, and whether the app went too, and no app data; a failed audit write is logged and doesn't undo the step.
Proves: page_data::tests::restore_and_delete_are_in_the_audit_log
Status: met

## Added to the history library (`history_file.rs`)

| Addition | For |
|---|---|
| Go back: a new version that points at the blocks of a kept one, after checking both that one and the newest | DS-R313 to R315 |
| Empty: all versions out and an empty one in, in one commit, with the next number | DS-R323 |
| Replace a file that can't be opened or emptied with a new, empty history that starts at a given number | DS-R324, DS-R325 |

Tried on 2026-12-24 with SQLite 3.55 and a prototype of the four tables (10 MB, 50 versions): going back took 11 ms and 8 KB, and version 50
stayed exact. Emptying took 49 ms, the file went from 12 MB to 32 KB, and no marked byte or name was left.
In a database set up like VAM's, a cleared picture stayed readable in the file. It was gone only with `secure_delete=ON`
and a `wal_checkpoint(TRUNCATE)`. So `workflow.rs:480` gets that setting and DS-R327 the checkpoint.

## What changes in DS2

| Rule | Now |
|---|---|
| DS-R210 (a history with no row) | One version with a number above 1 is taken back like "more than one" |
| DS-R228 (reasons of a refused press) | Also `deleting` |
| DS-R235 (no HEAD writer puts app data back) | Also folders with a mark (DS-R334) |
| DS-R203 (the row of a deleted page stays) | Only for pages deleted before this phase. DS-R331 removes the row |
| DS-R226 (`not_saved` becomes `safe`) | Also after going back or deleting |
| DS-R251 (apply ignores data folders of the register) | Also folders with a mark (DS-R334) |
| DS-R253 (keep the last good picture) | Not after going back or deleting (DS-R317, DS-R326) |

## Tests to add

- `tests/data_change_kill.rs`: a real child process goes back, deletes data and deletes an app, with a real database. 100 kills after a random
  wait and one after each step of the table above, also for a damaged and an unmoved app. A second process then checks files, version numbers, page, row
  and picture. It searches all of VAM's folders this phase owns for marks put in the data. The test fails if any step was never hit, and prints its seed. A row without a history file is a failure.
- DS1's kill test also kills "go back" and "empty", 50 times each.
- **Measure `secure_delete`:** time a normal write (a new run event, a press row, an updated picture) with the setting off and on, on a database file of
  realistic size, 1,000 writes each, median and slowest 1%. Report the numbers in the wave PR and here. If a normal write gets more than 10% slower, tell the coordinator before the wave merges.
  **Measured 2026-12-25** (release build, SQLite as bundled, a 234 MB database, 3,000 writes of each kind, off and on in turns, four runs):

  | Write | Median off | Median on | Slowest 1% off | Slowest 1% on |
  |---|---|---|---|---|
  | A new run event | 11 to 13 µs | 11 to 12 µs (no difference) | 55 to 190 µs | 107 to 202 µs |
  | A press: row and answer | 25 to 28 µs | 25 to 27 µs (no difference) | 4.7 to 5.3 ms | 0.2 to 0.8 ms |
  | An updated picture | 13 to 14 µs | 14 to 15 µs (6 to 7% slower) | 58 to 350 µs | 140 to 455 µs |

  The slowest 1% is when SQLite empties its log, which hits another write in each run; all writes together took the same time within 3%.
  With 60 apps and 6,000 presses in one database, no byte of a cleared picture or answer was left.
- New module `page_data.rs` with the steps, and `api/page_data.rs` with the routes.
- `docs/api/openapi.yaml` gets the three routes and the changed ones, and the SDK's generated types follow.

## Scenarios to add

VAM `e2e/scenarios/` (process):
- `an-owner-lists-the-versions-of-an-apps-data` (a press, a failed press and an agent's edit)
- `an-owner-looks-at-older-app-data-and-nothing-changes`
- `an-owner-goes-back-to-older-app-data` (then a press counts on from the old number, and going forward again works)
- `going-back-is-refused-while-an-agent-works`
- `only-the-owner-sees-app-data-and-an-admin-can-delete-it`
- `deleted-app-data-is-gone-and-the-app-starts-empty`
- `deleting-an-app-deletes-its-data` (refused while an agent works, then done; an app published again at the same path starts empty)
- `an-app-with-damaged-data-can-be-emptied` (uses DS2's `damage-app-data` step)
- `a-failed-save-tells-the-owner-once`

VAM `e2e/scenarios/` (firecracker), `pending` until the release PR's microVM job, where it must pass before the merge to main:
- `going-back-does-not-wake-an-older-machine`

All existing scenarios stay as they are and must stay green, `deleting-a-page-removes-its-versions` too.
Docs in the same phase: `orchestrator/notifications.md`, `orchestrator/api.md`, `storage/turn-commits.md`.

## Hand-off

- **DS4:** a delete leaves these for the daily cleanup: old manifests and chunks, `cache/files_v2/`, `kept/`, `templates/`, `snapshots/`, turn copies and background
  copies. It finds them by the marks in `data_removals`. When it deletes a workspace with two
  overlapping apps, it deletes the newer one first.
- **DS5:** build on the route shapes above. Turn the buttons off when `dataVersion` is used; VAM doesn't. Add `app_data.not_saved` to the
  notification settings, and texts for `app_in_use` and `app_busy` when an app is deleted. Take the app's name for the notice from its page id.
  Say that a delete doesn't reach what an agent already wrote into a chat.
- **DS6 (copies):** after a delete the version numbers go on and all older ones are gone, so a fresh full copy is due. A replaced file
  (DS-R324) can start at a lower number than the copy has seen.
- **Apps lane (UA2):** when both lanes meet, `by` says `agent` with the run id for a press whose row has `pressed_by` `agent`.

## Beyond the design

1. Deleting an app with data is refused while an agent works there or its run is paused. The design said "errors as today". Without this, the machine would write the data back (DS-R332).
2. Both deletes can also answer `app_busy` and 503, as going back does.
3. Emptying is a new version in the same file, not a removed file, so version numbers never repeat. The list shows it as `emptied` (DS-R303, DS-R323).
4. A damaged history can be deleted by its owner or an admin. The app then starts empty, because a person asked for it (DS-R324).
5. The same notice also reports unreadable data (DS-R336).
6. New error codes: `data_version_gone`, `app_data_not_saved`, and the reasons `not_moved` and `deleting`.
7. New answer fields: `data` with `hasPicture` on a look, `changed` on going back, `historyBytes` in the list.
8. VAM's whole database overwrites what it removes from now on (`secure_delete`). Writes that remove rows get a little slower. The build measures it (see "Tests to add").
9. If the machine's last changes can't be saved, going back is refused once (DS-R316).
10. A press sent again after going back or a delete gets "the stored answer has expired" (DS-R318).
11. A new table, `data_removals`, marks each delete. It lets VAM finish one that a crash cut off, and tells DS4 what to clean (DS-R334, DS-R340).
12. A delete cancels the app's outside actions that still wait for a yes (DS-R330).
13. The data of overlapping apps can't be deleted until the overlap is gone (DS-R343).
14. Data that hasn't been moved yet is deleted without moving it first (DS-R325), and the list answers 200 with `unreadable` for a damaged history (DS-R304).
15. The notice clears itself when a later save works (DS-R337).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | The mark, DS-R340 | internal fields; the notice is DS4's | the DS3 and DS4 threads, as the coordinator allowed at 20:19Z | none | Two fields for DS4's notice about a stuck delete (DS-R445): failed tries and time of the last notice. Tries at least hourly instead of daily, to match it |
| 2026-12-24 | The mark, DS-R331, DS-R334 | B (a field), rest A | the coordinator, 20:19Z, under Roshan's delegation | none | Asked by DS4: `older_folders` in the mark, one delete function that can run under the caller's locks, and DS4's own mark kinds are ignored here |
| 2026-12-24 | DS-R344, measuring `secure_delete` | added with the approval | the coordinator, for Roshan | none | Plain words when a delete is refused; the cost of a normal write is measured in the build |
| 2026-12-24 | DS-R332 | approved with the spec | chosen by the coordinator, for Roshan to confirm | none | Deleting an app with data is refused while an agent works there or its run is paused. Today it never is. |
| 2026-12-25 | DS-R12, DS-R26 (DS1) | A | the build | the DS3 build | Found by the kill test: bytes stayed behind the end of a history file when a kill fell between SQLite's commit and the cut of the file. Emptying and thinning now cut that tail |
| 2026-12-25 | DS-R334 | A | the build | the DS3 build | The mark of a finished delete of data alone doesn't block its folder: the app lives on, and its data set names the folder. The review of a background copy made before the delete still hides it |
| 2026-12-25 | DS-R320, DS-R330 | A | the build | the DS3 build | A press or an outside action that waited while the delete ran is refused after it (404 `page_not_found`, and reason `data_deleted`) |
| 2026-12-25 | DS-R339 | A | the build | the DS3 build | Known limit: a restore that is cut off right after its commit is not in the audit log. The version itself says who went back and when |
| 2026-12-25 | Words | A | the build | the DS3 build | Cancelled outside actions carry the reason `data_deleted`; an upload into a deleted app's folder is refused with words that say so; `app_data_not_saved` can carry `storage_failed`; every route can answer 503 `storage_unavailable`, as elsewhere; while a delete is being finished the app opens without a picture |
| 2026-12-25 | DS-R316 | A | the build | the DS3 build | Known limit: an approval that waits in an app session which a restore ended can't be sent afterwards |
| 2026-12-25 | DS-R12 (DS1) | A | the build | the DS3 build | Found by the kill test: a kill can leave a journal that SQLite had only begun, which SQLite neither plays back nor removes. Emptying a history again now takes it away |
| 2026-12-29 | DS-R300 | B | coordinator 2026-12-29 11:52Z | | `cause` may be `tables_changed` (FA-R76). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-30 | DS-R326 | B | Roshan 2026-12-30 04:20Z | | The old workspace and its copies are also searched for the data of an app that moved out (TA-R18). From `team-apps/1-own-place.md`. |
| 2026-12-30 | DS-R320 | B | Roshan 2026-12-30 18:53Z | | Going back in the data of an app in a place waits by the new rules of the line (TA-R58). From `team-apps/2-levels.md`. |
