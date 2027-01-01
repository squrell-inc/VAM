---
feature: data-sets
code: DS (DS4 uses DS-R400 to DS-R499)
lane: feat/data-sets
phase: DS4
title: Cleanup
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator, with the recommended answers and every item of "Beyond the design" (20:19Z, 20:24Z and 20:29Z on 2026-12-24), under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T20:29:40Z
design: https://claude.ai/artifact/GaqZKrjPmamacFXwAtWtUy (sections 3 to 8, phase DS4); repo copy design/data-sets.md
owner_page: https://claude.ai/artifact/8p948keJeJAKYEWgd2AHFq
tracker: this file until /build opens one
repos:
  - VAM           # vam-storage, vam-orchestrator, vam-cli, vam-e2e, sdk/typescript, e2e/, docs/
new_routes: []
changed_routes:
  - DELETE /v1/apps/{id}/spaces/{space}       # new option `appData=keep|delete`; 409 `app_data_choice_needed`, 409 `app_data_delete_begun`; 503 when an app's data can't be deleted
  - POST /v1/admin/reap                       # answer also counts emptied workspaces
  - POST /v1/pages/{pageId}/calls             # 403 `agent_not_runnable` also for an app of a shared agent that was switched off 30 days ago
depends_on_specs:
  - 1-history-file.md (DS1): thinning, DS-R21 to R24 and R29. DS4 adds one thing to it, see "Added to DS1's library".
  - 2-data-moves-in.md (DS2): the register, the daily job (DS-R258 to R260), the places that still hold app data.
  - 3-history-and-going-back.md (DS3): deleting an app's data and an app, at once. See "Who deletes what".
locked_decisions_relied_on:
  - Kept versions are all for 24 hours, the last of each hour for 7 days, the last of each day for 30 days, and always the newest (design section 3).
  - App data stays until its owner or an admin deletes it; deleting a workspace that has some needs `appData` (design sections 4, 5 and 9).
  - Saved work of failed runs goes after 30 days (design section 9, choice 3).
  - The shared store also holds evidence of runs, which the clean-up must not remove (design section 5).
---

# DS4: Cleanup

Line numbers are VAM `61eb8b6`. Planned tests are in crate `vam-orchestrator` (`src/`) unless marked (storage). Words used here:

| Word | Meaning |
|---|---|
| History, register, HEAD | As in DS2 |
| Workspace | A Space, with its folder `workspaces/<id>/` |
| Pass | One run of the daily clean-up |
| Counted time | Time VAM has measured itself, see DS-R400. Never the date |
| Piece | One file in the shared store `chunks/` |
| Mark | A row in the table `data_removals`: this data was deleted on purpose. State `started` or `done`. "With a mark" below means one of kind `data` or `app` that is `done` |

## Intent

Old versions go on schedule, deleted data really leaves the disk, and an app with data survives when its workspace goes.
Two rules carry the phase: **nothing is removed because of a date alone (DS-R400 to R404), and nothing is removed because something is missing (DS-R412).**

## Out of scope

- The routes to list, look, go back and delete, and what they remove at once: DS3.
- Copies outside the machine: DS6 builds on this clean-up.
- Pieces and disk images of workspaces deleted before this release (design section 8, "Later").
- Old saved file lists that hold no app data. They stay for ever, as today.
- The rule for when an idle workspace is due (`reap_expired_spaces`). It trusts the date, as today, see Hand-off.

## Who deletes what

| When | DS3 or DS4 | What |
|---|---|---|
| Owner deletes data or an app | DS3, at once | History content, page picture, stored answers, sleeping machines. Writes a mark first, and finishes a delete that was cut off (DS-R340) |
| Workspace deleted with `appData=delete` | DS4, at once | Calls DS3's "delete app" (DS-R331) for each app, then removes rows and folder as today |
| Next pass | DS4 | Everything in "Where app data can still be" that has a mark |
| Daily, without a mark | DS4 | Old versions, copies from before the move, saved work of failed runs |

### Where app data can still be

| Place | Without a mark | With a mark, or its workspace deleted (known from its mark, never from a missing row) |
|---|---|---|
| Versions in the history | By the table of DS-R21 | Gone at once (DS3) |
| Old saved file lists `workspaces/<id>/manifests/` | 30 counted days | Next pass |
| Pieces in `chunks/`, whole files in `cache/files_v2/` | Pieces: when nothing uses them in two passes in a row. Whole files: next pass, when no list has that file any more | The same |
| Disk images `templates/<id>/` | Those not made for today's HEAD: next pass | Next pass, all of them. With a workspace's folder: at once |
| Copies that background agents work on | When the job is decided, as today | Lists that aren't in use: next pass. The copy itself: when its job is decided |
| `sessions/<id>/`, also `turns/` | When the session ends, an app's session included. A folder that an ended session left there: 30 counted days, as for `kept/` | The same. A delete is refused while a run is live or paused |
| `data-sets/work/` of a move that was killed | Next pass, if nothing that makes a history runs (move, publish, copy, take back) | The same |
| Disk copies `snapshots/<id>/disk.ext4` made through the API | 30 counted days | Next pass |
| `kept/` (saved work of failed or stopped runs) | 30 counted days, longer while an app's data is `not_saved` or `unreadable` (DS-R422) | The same |
| `data-sets/<id>.aside-*` | 30 counted days | At once (DS3) |

## New tables (VAM's database, only VAM writes them)

| Table | Holds |
|---|---|
| `data_removals` | The marks: workspace, page, data folder, older names of that folder (`older_folders`, from the page's versions, only for finding old copies), kind, state, who, as admin or not, time. DS3 writes kinds `data` and `app`. DS4 writes `workspace` and `emptied` (DS-R444), with page and folder empty and, because rows may be gone by then, the workspace's owner, agent, last use and the apps already deleted. Every mark also has the number of failed tries and the time of the last notice. DS4's two kinds never block a folder (DS-R334) and never make app data removable |
| `cleanup_clock` | One row: counted seconds, the computer's boot id, last reading of the running clock and of the date, and a number that goes up at every clock jump and restart of the computer |
| `cleanup_passes` | Per data set and pass: counted time, highest version number and that version's recorded time, and the number from `cleanup_clock` |
| `cleanup_items` | Things that wait: kind, name, counted time when first seen, for a piece its file time then, and the mark it belongs to, if any |

## Requirements

### The clock guard

**DS-R400** WHEN VAM measures time for the clean-up THE SYSTEM SHALL add up only what the computer's running clock shows (`CLOCK_BOOTTIME`, which setting the date doesn't change), once a minute, and add nothing for a restart of the computer, a reading that went back or one that can't be made. A restart of vamd alone loses nothing.
Proves: cleanup::clock::tests::setting_the_date_never_changes_counted_time; cleanup::clock::tests::a_new_boot_adds_nothing; cleanup::clock::tests::a_vamd_restart_keeps_counting
Status: met

**DS-R401** WHEN a pass has handled a history THE SYSTEM SHALL note the counted time and the highest version number it saw, and take as a version's counted age the time since the first note that includes it, or zero without one.
Proves: cleanup::tests::a_version_is_as_old_as_the_first_note_that_saw_it; cleanup::tests::a_version_no_pass_has_seen_is_new
Status: met

**DS-R402** WHEN a history is thinned by age THE SYSTEM SHALL remove a version only if the table of DS-R21 would remove it at today's date **and** would also remove it with its counted age in place of its age by date, the hour and the day being those recorded with the version.
Proves: cleanup::tests::a_date_ten_years_ahead_removes_nothing_too_early; cleanup::tests::a_date_in_the_past_removes_nothing; cleanup::tests::versions_stamped_in_1970_are_kept_their_full_time; cleanup::tests::with_a_right_clock_the_table_of_ds_r21_is_reached_in_31_passes
Status: met

**DS-R403** WHEN, at any one-minute reading or start of vamd since the last pass that noted this history, the date and counted time had moved more than 5 minutes apart, or the computer was restarted, or no pass noted it before, or a version has an earlier time than one with a lower number, THE SYSTEM SHALL keep every version first seen in this pass until its counted age is over 30 days, because its recorded hour and day can't be trusted; and such a version SHALL never make one with a lower number count as not the last of its hour or day. Neither SHALL a version from the other side of a jump or restart: the same recorded day before and after one may be two days. A jump that was corrected before the pass counts too.
Proves: cleanup::tests::a_jump_that_was_corrected_before_the_pass_still_counts (also when the pass between them couldn't handle this history); cleanup::tests::versions_from_a_day_with_a_clock_jump_are_never_merged_by_hour_or_day; cleanup::tests::the_same_day_before_and_after_a_jump_is_two_days; cleanup::tests::a_version_with_a_wrong_time_never_pushes_out_an_older_one; cleanup::tests::a_clock_that_restarts_at_the_same_time_every_day_merges_nothing
Status: met

**DS-R404** WHEN the notes name a higher version than the history has, or one whose recorded time is another there (a replaced history, DS-R324), THE SYSTEM SHALL drop the notes of that data set and start counting again, and when a row of `cleanup_clock` is missing or unreadable it SHALL start all counting again from zero.
Proves: cleanup::tests::notes_ahead_of_the_history_are_dropped; cleanup::tests::notes_of_a_replaced_history_are_dropped; cleanup::clock::tests::a_lost_clock_row_starts_from_zero
Status: met

**DS-R405** WHEN anything else in this phase waits a number of days THE SYSTEM SHALL count them in counted time from the pass that first saw it, never from a file's date.
Proves: cleanup::tests::thirty_days_are_counted_from_the_first_sight_for_every_kind; cleanup::tests::a_date_jump_makes_nothing_due
Status: met

### A pass

**DS-R406** WHEN 24 hours of counted time have passed since the last finished pass, or none ever finished, THE SYSTEM SHALL start one, soon after a start of vamd too, in the job of DS-R258 but on its own condition.
Proves: cleanup::tests::a_pass_runs_once_per_counted_day_also_with_daily_restarts
Status: met

**DS-R407** WHEN vamd runs without its database, or a register, mark or clean-up table can't be read, THE SYSTEM SHALL remove nothing; `sweep_orphan_manifests` and `sweep_orphan_copies` at the start of vamd (`reconcile.rs:252`), which today run on an empty stand-in database too, don't run then.
Proves: cleanup::tests::the_fallback_store_removes_nothing; reconcile::tests::no_sweep_runs_on_the_fallback_store; cleanup::tests::an_unreadable_table_ends_the_pass
Status: met

**DS-R408** WHEN one workspace or history fails in a pass THE SYSTEM SHALL log it, go on with the others, and try that one again in the next pass.
Proves: cleanup::tests::one_failure_does_not_stop_the_pass
Status: met

**DS-R409** WHEN a pass is killed at any moment THE SYSTEM SHALL have lost nothing that should stay, and finish the rest in the next pass.
Proves: a_killed_pass_removes_nothing_that_is_used (tests/cleanup_kill.rs: 100 random kills, and one after each kind of removal)
Status: met

**DS-R410** WHEN a pass searches file lists and run records for pieces THE SYSTEM SHALL use its own read connection to VAM's database and hold neither the store's lock nor any workspace's lock during the search.
Proves: cleanup::tests::presses_and_starts_go_on_during_a_pass
Status: met

**DS-R411** WHEN a pass ends THE SYSTEM SHALL write event `vam.v1.workspace.app_data_cleaned` with counts, bytes and reasons, and log no file name, no folder and no byte of app data.
Proves: cleanup::tests::the_event_has_counts_and_no_names
Status: met

### What may never be removed

**DS-R443** WHEN a workspace has a mark in state `started` THE SYSTEM SHALL thin only its other apps' histories and remove nothing else of it in the pass, because DS3 (DS-R340) or DS-R444 finishes that delete first. A pass SHALL never call DS3's delete, so data that people saved after deleting is safe.
Proves: cleanup::tests::a_started_delete_is_left_alone; cleanup::tests::data_saved_after_a_delete_is_never_touched
Status: met

**DS-R412** WHEN a history, set-aside file or register row has no page, no row or no file, but no mark, THE SYSTEM SHALL keep it and write event `app_data_orphan_kept`, and never take "nothing points to it" as a reason to delete app data.
Proves: cleanup::tests::a_history_without_a_row_or_mark_stays; cleanup::tests::an_empty_register_removes_no_history
Status: met

**DS-R413** WHEN a history is unreadable or in a newer format THE SYSTEM SHALL thin nothing in it, set or keep state `unreadable`, and remove no old copy of that app's data from before the move unless that app itself has a mark, because it may be the only good one. When a list with such a copy is due because of another app, it SHALL be replaced by a list with only the folders of such apps. All this holds too for an app that isn't moved yet, whose move failed, or that overlaps another.
Proves: cleanup::tests::a_damaged_history_keeps_its_old_copies; cleanup::tests::deleting_one_app_never_removes_the_only_copy_of_another (unreadable, not moved, move failed)
Status: met

### Thinning

**DS-R414** WHEN a pass thins a history THE SYSTEM SHALL hold the workspace's turn for app calls (`app_queue`), so a press waits as it does for another press, and try again every hour if it can't get the turn.
Proves: cleanup::tests::a_press_during_thinning_waits_and_is_saved; cleanup::tests::an_app_in_use_all_day_is_still_thinned
Status: met

**DS-R415** WHEN vamd starts THE SYSTEM SHALL read the size limit per history from `VAMD_APP_DATA_HISTORY_MAX_BYTES`, 2 GB by default, and use the default with a warning if the value isn't a whole number of at least 64 MiB.
Proves: cleanup::tests::the_limit_setting_and_its_default
Status: met

**DS-R416** WHEN a saved version leaves a history over the limit THE SYSTEM SHALL soon after, without waiting for the next pass, remove the oldest versions (DS-R22) until it is at most 80% of the limit. If 80% can't be reached, it SHALL stop as soon as the history fits the limit, or, as DS-R22 says, only the newest two are left, even if those are over the limit. The clock guard doesn't apply here, because only size counts.
Proves: cleanup::tests::over_the_limit_the_oldest_go_the_same_hour; cleanup::tests::a_big_newest_version_doesnt_cost_more_than_the_limit_asks; cleanup::tests::one_huge_bad_save_never_removes_the_version_before_it; cleanup::tests::trimming_by_size_never_removes_by_age
Status: met

### Old copies

**DS-R417** WHEN a moved app's data is in an old saved file list of its workspace or of a background copy of it, under any data folder that the register, a kept version of the page or the mark names, THE SYSTEM SHALL remove that list 30 counted days after a pass first saw it, or in the next pass if the data has a mark. If another app now has a register row or a published page with that folder, the 30 days hold, because the list may be that app's; a list that was noted stays noted when its folder name is no longer known. A list goes only in a pass that has checked every block of the newest version of each moved app with data in it, except an app with a mark; a failed check sets `unreadable`, and DS-R413 applies. The same check comes before DS-R423 removes a set-aside history. An app that never had a version with files, and has files in the list, counts as unreadable here.
Proves: cleanup::tests::copies_from_before_the_move_go_after_thirty_days; cleanup::tests::a_mark_makes_old_copies_due_at_once; cleanup::tests::a_list_under_an_older_folder_name_is_found; cleanup::tests::an_app_published_at_a_deleted_apps_folder_keeps_its_copies; cleanup::tests::one_bad_block_in_the_newest_version_keeps_the_old_copies
Status: met

**DS-R418** WHEN a file list is in use THE SYSTEM SHALL keep it: HEAD; every list of a published page; the turn commits of a run that is live, paused or parked; every list that a background job names (base, and both lists of a send back) until the job has ended and its copy is gone; the list named in a live session's `app-data.json`.
Proves: cleanup::tests::every_kind_of_list_in_use_stays (one case per kind)
Status: met

**DS-R419** WHEN a pass removes a workspace's file lists or disk images THE SYSTEM SHALL hold that workspace as DS-R259 and R260 say and `HEAD.lock`, read HEAD again under them, and first point the newest row of `snapshots` at HEAD, which `restore_head_from_snapshot_if_missing` uses. If HEAD is missing, empty or unreadable, or its list is, it SHALL remove no list and no disk image of that workspace. No list SHALL go before HEAD, the list it names, any list that replaces it, the pieces of a list written in this pass, and their folders are forced to disk; emptying does the same.
Proves: cleanup::tests::head_that_changes_during_the_pass_is_kept; cleanup::tests::a_lost_head_is_restored_after_a_clean_up; cleanup::tests::a_workspace_without_a_good_head_is_left_alone; cleanup::tests::new_lists_are_on_disk_before_old_ones_go (records the order of syncs and removals)
Status: met

**DS-R420** WHEN a workspace with a data set, or with a mark, is cleaned THE SYSTEM SHALL remove its disk images in `templates/` that weren't made for today's HEAD, with a mark all of them, and the next start SHALL build a new one. Removing a workspace's folder for any reason SHALL remove its `templates/<id>/` too, a background copy's included.
Proves: app_retention::tests::disk_images_go_with_the_workspace_and_with_a_copy; cleanup::tests::old_disk_images_go_and_the_next_start_works
Status: met

**DS-R421** WHEN a disk copy `snapshots/<id>/disk.ext4` of a workspace with a data set or mark is due by the table above THE SYSTEM SHALL remove that file and leave `meta.json`, which is all that a restore reads (`manager.rs:3976`).
Proves: cleanup::tests::a_restore_works_after_its_disk_copy_went; cleanup::tests::a_deleted_workspace_is_cleaned_until_nothing_is_left
Status: met

**DS-R422** WHEN a folder in `kept/` has been there for 30 counted days THE SYSTEM SHALL remove it, for every workspace, unless an app of that workspace has state `not_saved` or `unreadable`, with or without a mark, because the folder may hold its only newest data (DS-R237). The workspace is known from the session id in the folder's name; if it isn't, the folder SHALL stay while any app on the node has such a state. It SHALL set the `workspace_kept` row, if there is one, to `removed`, and log the id. The same goes for a folder in `sessions/` whose session has ended. WHEN an app's session ends and its files are saved THE SYSTEM SHALL remove its folder at once, as for a run.
Proves: cleanup::tests::the_folder_of_an_ended_session_goes_after_thirty_days; session_end::tests::the_files_of_an_app_session_go_when_it_ends; cleanup::tests::saved_work_of_failed_runs_goes_after_thirty_days; cleanup::tests::saved_work_stays_while_an_app_is_not_saved (also unreadable, and for data entered after a delete); cleanup::tests::a_kept_folder_without_a_row_or_workspace_is_handled
Status: met

**DS-R423** WHEN a set-aside history (`<id>.aside-<time>`, DS-R210) has been there for 30 counted days and its app's history is readable THE SYSTEM SHALL remove it.
Proves: cleanup::tests::a_set_aside_history_goes_after_thirty_days
Status: met

### Pieces in the shared store

**DS-R424** WHEN a file list is removed by DS-R417, a published version's list by `delete_manifest`, by emptying (DS-R436), or with a workspace's folder for any reason (`remove_space_tree_in`: deleted, idle, a background copy), THE SYSTEM SHALL first note all its pieces, and the name in `cache/files_v2/` of each file they made up, and force the notes to disk before the list or folder goes. Only pieces and names of files in a mark's folders name that mark, or all of them for a `workspace` mark. It SHALL look at no other piece, ever.
Proves: cleanup::tests::pieces_are_noted_and_on_disk_before_the_list_goes; cleanup::tests::a_piece_nobody_noted_is_never_looked_at; app_retention::tests::every_way_a_workspace_goes_notes_its_pieces; app_retention::tests::a_list_that_cant_be_read_now_keeps_the_folder; app_retention::tests::pieces_of_deleted_data_belong_to_its_mark_too (emptying too)
Status: met

**DS-R425** WHEN a noted piece is used by nothing in two passes at least 24 counted hours apart, and nobody stored it again in between, THE SYSTEM SHALL remove it. A noted whole file in `cache/files_v2/` SHALL go in the next pass if no file list has that file any more, whatever happens to its pieces, because it is only a cache. If a pass finds it used, the count starts again; if a run record uses it, the note is dropped, because records stay.
Proves: cleanup::tests::a_piece_goes_in_the_second_pass; cleanup::tests::a_piece_used_again_between_the_passes_stays; cleanup::tests::a_cached_file_goes_when_a_record_keeps_its_piece; an-app-that-was-deleted-leaves-nothing-on-the-disk
Status: met

**DS-R426** WHEN VAM asks whether a piece is used THE SYSTEM SHALL count every file list of every workspace, and every record of a run that names it: events in `workflow_outbox` (also inside the signed `vam.v1.run.attested`), receipts, and the telemetry files on disk.
Proves: cleanup::tests::evidence_of_a_run_is_kept (one case per kind of record: arguments, output, answers, replay); a-run-can-still-be-exported-after-its-workspace-was-cleaned
Status: met

**DS-R427** WHEN a file list or run record can't be read THE SYSTEM SHALL remove no piece in that pass and say so in the event.
Proves: cleanup::tests::one_unreadable_list_stops_the_removal_of_pieces
Status: met

**DS-R428** WHEN VAM stores a piece that is already there (`put_chunk`) THE SYSTEM SHALL renew its file time, and a removal SHALL compare that time under a lock that `put_chunk` also takes, so a piece that someone is just storing is never removed.
Proves: gc::tests::a_piece_stored_again_during_a_removal_survives (storage; 1,000 rounds with two threads); cas::tests::storing_again_renews_the_time (storage)
Status: met

**DS-R429** WHEN a piece leaves the shared store THE SYSTEM SHALL have it on the noted list; one function removes pieces, and it takes that list. `WorkspaceManager::gc`, `sweep_unreferenced_chunks` and the size limit in `cache.rs:294-340`, which nothing starts today and which would delete evidence of runs, go out of the code, and the tests that call them (`gc.rs`, `workspace.rs`, `session_end.rs`) are rewritten to the new function.
Proves: gc::tests::only_noted_pieces_can_be_removed (storage)
Status: met

**DS-R430** WHEN these are gone or were made without the marked data, THE SYSTEM SHALL delete a mark of kind `data` or `app`: lists with its folder names (HEAD doesn't count, nor any list under a folder that another app now has a register row or published page for: DS-R417 handles those), disk images, turn copies, background copies and disk copies of that workspace, and the noted pieces and cached files that name the mark. `kept/` doesn't count, nor a piece that a run record or a list without the marked data still uses. It SHALL not delete it earlier, because until then the mark also keeps the folder out of HEAD (DS-R334): turn copies, background copies and old lists that could write it back must be gone first.
Proves: cleanup::tests::a_mark_stays_until_the_last_piece_is_gone; cleanup::tests::a_mark_stays_while_a_background_copy_holds_the_folder; cleanup::tests::a_mark_goes_when_the_folder_was_published_again; cleanup::tests::a_mark_goes_when_other_files_share_its_pieces
Status: met

### When a workspace goes

**DS-R431** WHEN a published app has a register row and its history is anything but one empty version, also when it can't be read, or its state is `not_saved`, or has no row but a history or set-aside file (DS-R210 takes it back first), or has no row but files in its data folder in HEAD (not moved yet, or the move failed), THE SYSTEM SHALL count it as an app with data in DS-R432 to R440. An app without data goes with its workspace, as today, but if it has a register row, a history or a set-aside file, through DS-R331, so none of them stays behind.
Proves: app_retention::tests::an_app_without_data_leaves_no_history_behind; app_retention::tests::a_history_without_a_row_counts_as_data; app_retention::tests::which_apps_count_as_apps_with_data (one case per state: moved, not moved, move failed, overlap, unreadable, first save failed, empty)
Status: met

**DS-R432** WHEN `DELETE /v1/apps/{id}/spaces/{space}` comes without `appData` for a workspace that has an app with data THE SYSTEM SHALL answer 409 `app_data_choice_needed`, name the two choices and how many apps, and change nothing. Without such an app the option isn't needed and is ignored.
Proves: deleting-a-workspace-with-app-data-needs-a-choice; deleting-a-space-erases-it-at-once
Contract: DELETE /v1/apps/{id}/spaces/{space}, 409
Status: met

**DS-R433** WHEN `appData` is anything but `keep` or `delete` THE SYSTEM SHALL answer 400, and check in this order: allowed, found, 400, still in use (409 as today; with an app with data also the cases of DS-R319), choice needed.
Proves: the_order_of_refusals (tests/apps_api.rs)
Contract: DELETE /v1/apps/{id}/spaces/{space}, 400
Status: met

**DS-R434** WHEN a workspace is deleted with `appData=delete` THE SYSTEM SHALL delete each app with DS3's function (DS-R331) under the locks it already holds, of two apps with overlapping folders the newer one first (DS-R343), then remove the rows and the folder as today, and answer `{spaceId, deleted: true}`.
Proves: deleting-a-workspace-and-its-app-data-leaves-nothing-on-the-disk; app_retention::tests::overlapping_apps_go_newest_first
Contract: DELETE /v1/apps/{id}/spaces/{space}, 200
Status: met

**DS-R435** WHEN a workspace is deleted with `appData=keep` THE SYSTEM SHALL empty it (DS-R436) and answer `{spaceId, deleted: false, emptied: true, appsKept: <number>}`.
Proves: a-workspace-deleted-with-keep-still-runs-its-app
Contract: DELETE /v1/apps/{id}/spaces/{space}, 200
Status: met

**DS-R436** WHEN a workspace is emptied THE SYSTEM SHALL keep only: its row and the caller's ref, each app with data (page, versions, address, pins, people it is shared with, call records), its register row and its history, and a new HEAD with nothing but the files of those apps' published versions. All else that a deletion removes today SHALL go: chats, runs' texts, other files, other pages, background copies, sleeping machines, prompts, disk images. The link from a kept page to its old chat is cleared.
Proves: app_retention::tests::emptying_removes_all_a_delete_removes_except_the_apps (compares every table and folder with a full delete); a-workspace-deleted-with-keep-still-runs-its-app
Status: met

**DS-R437** WHEN emptying is cut off at any moment, a published version or an app's history can't be read, or an app with data can't be moved, THE SYSTEM SHALL lose no app, no history and no published file: it first moves apps that aren't moved yet (DS-R205), the new HEAD is on disk before any row goes, and a failed move or read stops the emptying before a row or file went (409 on the delete route, with the reason). These reads and moves are done before the mark of DS-R444 is written. The reaper leaves such a workspace alone until a day later.
Proves: app_retention::tests::an_app_that_was_never_moved_is_moved_before_emptying; app_retention::tests::an_unreadable_app_stops_the_emptying (published files, and history)
Status: met

**DS-R444** WHEN a workspace is emptied or deleted THE SYSTEM SHALL first finish every `started` delete of its apps (DS-R340; if that fails, 503 and nothing changes), then write a mark `emptied` or `workspace` as `started`, forced to disk before the first change, and set it to `done` after the last step.
- While the call or round that wrote the mark is at work, DS-R442 applies. After it was cut off or failed late, runs, publishes, uploads and apply or send back of a background job are refused with 409 as for a workspace in use, and presses and the data routes with 503 `app_data_unavailable`, reason `deleting`.
- The removal also holds the workspace's reservation, which a background apply takes.
- The point of no return is the first of: the new HEAD, a row or a folder of the workspace removed. A failure before it takes the mark back before the answer (503, with DS3's code), so nothing is deleted later. Apps already deleted stay deleted, the rest is as before. A failure after it leaves the mark, answers 503 with reason `deleting`, and is finished as if cut off.
- Cut off: it is finished when VAM starts, before that workspace gets a machine, or else by the next reaper round. Whoever finishes takes the turn and the lock first and then reads the mark again; without a `started` mark there is nothing to do. A lock left by the dead one is cleared as in DS-R260.
- Emptying points the newest row of `snapshots` at the new HEAD before it removes any list (DS-R419).
- A `workspace` mark goes when its disk copies, disk images, lists and noted pieces are gone, counted as in DS-R430. An `emptied` one stays until the workspace is used again, which is how DS-R438 knows.
Proves: app_retention::tests::emptying_or_deleting_cut_at_every_step_is_finished_before_a_machine_starts; app_retention::tests::a_failed_delete_is_never_finished_later (also with a reaper round waiting for the turn); app_retention::tests::a_lost_head_after_emptying_gives_the_emptied_files; app_retention::tests::a_background_apply_never_writes_into_an_emptied_workspace; app_retention::tests::a_started_app_delete_is_finished_first; app_retention::tests::nothing_is_accepted_in_a_half_deleted_workspace
Contract: DELETE /v1/apps/{id}/spaces/{space}, 503
Status: met

**DS-R445** WHEN finishing a removal that was cut off, or failed late, has failed three times, also DS3's delete of one app (DS-R340), THE SYSTEM SHALL send one notice `workspace.removal_stuck`, severity `warn`, to the owner of the workspace, or of the app, and to every org admin and operator, at most once in 24 hours for each workspace, and go on trying, at least once an hour. The notice names the agent and the workspace id, says why in VAM's own words (disk full, files can't be read, an app's data can't be deleted: with its page id) and what to do, and holds no app title, file name or data. It is resolved when the work is finished, and emptying or deleting the workspace doesn't remove it, nor the notices of apps that stay.
- Trying again by hand: the same `DELETE` call is allowed while the mark is `started`, is judged by the mark when the workspace's row is gone, and tries at once. `POST /v1/admin/reap` tries all of them at once.
- With a delete begun, `delete` finishes it and answers `deleted: true`; `keep` or no choice never does, and answers 409 `app_data_delete_begun`, says that a delete has begun, and names the apps already gone (`deletedPageIds`). With an emptying begun, `keep` finishes it, `delete` finishes it and then deletes, and none is judged as a new call.
Proves: app_retention::tests::a_stuck_removal_tells_the_owner_and_the_admins_once_a_day; app_retention::tests::keep_never_carries_out_a_delete; app_retention::tests::a_stuck_removal_can_be_tried_again_by_hand (each `appData`, and with the row gone); app_retention::tests::a_stuck_app_delete_gives_the_notice_too; notifications::tests::a_finished_removal_clears_the_notice
Contract: DELETE /v1/apps/{id}/spaces/{space}, 200, 409 and 503; POST /v1/admin/reap, 200
Status: met

**DS-R446** WHEN deleting a workspace answers 503 because of an app THE SYSTEM SHALL name in the answer the apps already deleted (`deletedPageIds`, empty if none) and the one that failed (`failedPageId`), beside `errorCode` and `reason`, and the CLI and the SDK's typed error SHALL show both.
Proves: a_failed_delete_names_what_went_and_what_failed (tests/apps_api.rs); vam-cli cli_tests::a_failed_space_delete_lists_the_apps; sdk client tests "deleteSpace gives the apps of a failed delete"
Contract: DELETE /v1/apps/{id}/spaces/{space}, 503
Status: met

**DS-R442** WHEN a workspace is emptied or deleted THE SYSTEM SHALL hold its turn for app calls and its write lock, taken in this order, from the first check to the last removal, and `HEAD.lock` only while it reads and writes HEAD itself, never while it calls DS-R331, which takes that lock, and a run or press that comes meanwhile SHALL wait or be refused as DS-R260 says, never start in a half-emptied workspace.
Proves: app_retention::tests::a_run_that_starts_during_emptying_waits
Status: met

**DS-R438** WHEN a shared agent's workspace is idle past its limit and has an app with data THE SYSTEM SHALL empty it instead of deleting it, once, and again only after it was used and is idle again ("used" is `last_active_at`, as today: a run, a chat or asking for the ref, not a press); its audit record is `space.emptied`, and `POST /v1/admin/reap` answers with `emptied` and `emptiedSpaceIds` beside today's fields.
Proves: an-idle-workspace-with-an-app-is-emptied-and-the-app-still-works; an-idle-shared-space-is-reaped-within-its-ttl; app_retention::tests::an_emptied_workspace_is_not_emptied_every_minute
Contract: POST /v1/admin/reap, 200
Status: met

**DS-R439** WHEN a shared agent has been switched off for 30 days THE SYSTEM SHALL empty its workspaces with an app with data, keep those apps for looking only, and answer their presses with 403 `agent_not_runnable`; the owner can still look and delete.
Proves: app_retention::tests::a_switched_off_agent_keeps_its_apps_for_looking; app_call::tests::a_press_after_the_agent_was_switched_off_is_refused
Contract: POST /v1/pages/{pageId}/calls, 403
Status: met

**DS-R440** WHEN the same ref is asked for again after emptying THE SYSTEM SHALL answer with the same workspace, so the app keeps its address and its customer.
Proves: a-workspace-deleted-with-keep-still-runs-its-app
Contract: POST /v1/apps/{id}/spaces, 200
Status: met

**DS-R441** WHEN someone uses `vam apps spaces delete` THE SYSTEM SHALL offer `--app-data keep|delete` and, on `app_data_choice_needed`, print the two commands to choose from; `deleteSpace` in the SDK SHALL take an optional `appData` and hand on the typed error.
Proves: vam-cli cli_tests::deleting_a_space_with_app_data_asks_for_the_choice; sdk client tests "deleteSpace sends appData"
Status: met

## Added to DS1's library

Thinning takes, beside the time and the size limit, the list of versions it may remove by age. A version that isn't on it, or was saved since the list was made, is kept.
The size limit (DS-R22) ignores the list, and now keeps the newest two versions, where the code of #524 keeps one: change it, and add `history_file::tests::the_size_cap_keeps_the_newest_two` (storage). DS-R21 and its tests stay as they are. One unit test for the list, and a row in DS1's Spec changes.

## Tests to add

- **Kill tests to write first**, before any code that removes: a cut after each step of emptying and of deleting a workspace, with `keep`, `delete` and a failed app; a cut between noting pieces, writing a list and removing one; and a delete of one app while another in the same workspace is damaged or not moved.
- `cleanup::clock` reads its two clocks through a trait, so tests set the date and the running clock apart. The property test for DS-R402 makes 1,000 random histories
  with random date jumps, restarts and pauses, runs the passes, and compares with the true age: no version may go before the design's table allows it. It prints its seed.
- `tests/cleanup_kill.rs`: a real child process with a real database and store. After each kill, every HEAD, page and kept version opens and every run record resolves.
- `emptying_removes_all_a_delete_removes_except_the_apps` lists the database's tables itself, so a table added later fails the test until someone decides.
- Three new e2e steps. `clean-up-after: { days: N }` stops vamd, adds N days to `cleanup_clock`, starts it and waits for a finished pass.
  `node-files-lack: { text }` fails if VAM's database or any file below the node's drive9 and snapshot folders holds the text. `space-of-app: { space, app, ref }` makes a personal workspace one of a shared agent, because a shared agent's own runs may not publish apps (AS-R22). The scenarios use a text that only a press sent, never an agent, so no run record has it. Before the delete, each scenario checks that the same search finds it.
- **What no test here proves:** a computer that is off for months, and disk images on a microVM (build threads have no KVM; the image tests make them without a boot).

## Scenarios to add (VAM `e2e/scenarios/`, process)

- `an-app-that-was-deleted-leaves-nothing-on-the-disk` (needs DS3)
- `deleting-a-workspace-with-app-data-needs-a-choice`
- `deleting-a-workspace-and-its-app-data-leaves-nothing-on-the-disk` (needs DS3)
- `a-workspace-deleted-with-keep-still-runs-its-app`
- `an-idle-workspace-with-an-app-is-emptied-and-the-app-still-works`
- `a-run-can-still-be-exported-after-its-workspace-was-cleaned`

The existing scenarios for deleting and reaping workspaces have no app data and must stay green unchanged.
Docs in the same phase: `storage/turn-commits.md` (30 days for `kept/`), `telemetry/event-catalog.md`, `api/openapi.yaml`, the node settings page, and a new short page on what "deleted" means.

## What stays, and the docs must say so

- **Records of runs.** If an agent printed app data or got it as input, the run's events, receipt and evidence still hold it. With `appData=delete` or after deleting an app, that is not removed.
- Chats that mention the data stay until their workspace is deleted.
- After a delete the files are gone, but VAM doesn't overwrite the disk.
- "30 days" means 30 days that the computer was on, and up to two days more, because the clean-up runs once a day.

## Hand-off

- **Follow-up, the first one to pick up on this lane:** the reaper itself trusts the date, today and after this phase. A clock that jumps ahead makes it empty idle shared workspaces early: chats go, apps and their versions stay. It could use counted time too.
- **DS5 (Squrell App):** a text for the notice `workspace.removal_stuck`.
- **DS3 (agreed):** writes the mark before it empties a history, finishes what was cut off (DS-R340), and has the "delete app" function (DS-R331). It names `older_folders` in the mark, and the function runs under the turn and write lock that DS4 already holds. The phase that is built first makes the table with all its fields.
- **DS6:** a version that left a history, or a mark, is what it removes from the copies.
- **SDK:** `appData` and the fields of DS-R446 in `@squrell/app-sdk` needs a new SDK version, which Roshan approves on npm.
- **Release:** DS2, DS3 and DS4 are released together. Copies from before the move go 30 days later at the earliest. At once or in the first passes go: old disk images, data that someone deletes, and versions over the size limit.

## Beyond the design

1. The clock guard (DS-R400 to R405). The coordinator asked for it. While a computer is off, nothing gets older. After a day with a restart or a clock jump, that day's versions are not thinned to one an hour or a day; they stay whole for 30 days, so a computer that restarts daily keeps more.
2. The size limit also acts between two passes, and trims to 80% (DS-R416). It always keeps the newest two versions, also over the limit (DS-R22).
3. A program gets new answer fields: `emptied` and `appsKept` on delete, `emptied` and `emptiedSpaceIds` on reap.
4. The option `appData` in the CLI and the SDK (DS-R441).
5. An emptied workspace gets the files of the published version of its apps. Changes an agent made but never published go.
6. An app without any data still goes with its workspace, as today.
7. Presses in an app of an agent switched off for 30 days answer 403 `agent_not_runnable`, an existing code.
8. `disk.ext4` of snapshots made through the API is removed (DS-R421). Nothing in VAM reads it today.
9. Two new events, four tables, and two e2e steps.
10. The unused, unsafe clean-up functions are taken out of the code (DS-R429).
11. Saved work of failed runs stays longer than 30 days while an app's data in that workspace isn't saved (DS-R422).
12. A workspace isn't emptied while one of its apps can't be moved or read (DS-R437). `appData=keep` then answers 409 with the reason.
13. While a workspace is being emptied or deleted, or that was cut off, it accepts no run, press, publish or upload (DS-R444).
14. Deleting a workspace can answer 503 if one app's data can't be deleted. The workspace stays; apps deleted before that one stay deleted (DS-R444).
    The answer names both (`deletedPageIds`, `failedPageId`, DS-R446).
15. Deleting a workspace that has an app with data is also refused while a run is paused or just ending, as DS3 does for one app (DS-R433).
16. A new notice, `workspace.removal_stuck`, to the owner and the admins, also for DS3's delete of one app, so neither stays closed without anyone knowing (DS-R445).
17. A repeated workspace delete with `keep`, or without a choice, is refused with a new code, 409 `app_data_delete_begun`, once a delete has begun (DS-R445).
18. A set-aside history goes after 30 counted days (DS-R423), and the newest snapshot row is pointed at today's HEAD (DS-R419).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | DS-R433, DS-R444 to R446 | approved with the spec | the coordinator, 20:24Z and 20:29Z, for Roshan | none | Found in review: a workspace that is being removed is closed, a stuck removal gives a notice, `keep` never carries out a delete |
| 2026-12-24 | DS-R403, R413, R416, R417, R419, R418, R431 | after approval, as the coordinator asked at 20:29Z | the coordinator, for Roshan | none | Last check for wrongful loss: 9 rare cases closed |
| 2026-12-24 | DS-R416 | B | chosen by the coordinator, 20:36Z, under Roshan's delegation | none | The size limit keeps the newest two versions, as DS-R22 now says |
| 2026-12-25 | DS-R422, "Where app data can still be" | A | the build | the DS4 build | Found by the first run of two scenarios: the folder of an app's session was never removed after the session ended, so deleted data stayed on the disk for good. It goes when the session ends now, and folders left from before go after 30 counted days |
| 2026-12-25 | DS-R431 to R440 | none, a fact | the build | the DS4 build | A run of a shared agent can't publish an app since App switches exist (AS-R9, AS-R22, 2026-12-10). So today only workspaces from before that hold apps with data. The rules stay for them and for later. The scenarios make such a workspace with the step `space-of-app` |
| 2026-12-25 | DS-R403 | A | the build | the DS4 build | A day in which the clock jumped counts as two days, so the last version before the jump and the last after it both stay |
| 2026-12-25 | DS-R433 | A | the build | the DS4 build | The check that closes a workspace is also made where a run reserves its workspace, so a start that was already on its way waits or is refused |
| 2026-12-25 | DS-R431, DS-R436 | A | the build | the DS4 build | Of two apps whose data folders overlap, the newer one is deleted first, as deleting an app asks. Without that the older one was refused |
| 2026-12-25 | DS-R431, DS-R437 | A | the build | the DS4 build | From the review. An app whose folder lies in another one's, and whose files that other history holds, counts as an app with data. An app without data never stops the emptying, whatever stopped its move |
| 2026-12-25 | DS-R421, R422, R424, R426, R430, R443, R444 | none, repaired | the build | the DS4 build | From the review: a deleted workspace is visited until its mark can go; a list that can't be read now stops the removal instead of leaving its pieces unnoted; saved work stays while a delete isn't finished; run records behind a linked folder are read; a mark stays while HEAD is bad and a background copy exists; an upload is checked again under the lock |
| 2026-12-25 | DS-R424, DS-R430 | A, known limit | the build | the DS4 build | Pieces of an older published version's own file list are noted without a mark. They go in the same two passes, but such a mark may go a pass earlier |
| 2026-12-25 | DS-R403 | A, known limit | the build | the DS4 build | A clock jump in the middle of a pass is seen by the next pass only. Date and counted age must both agree, so nothing goes early |
| 2026-12-30 | DS-R417 | B | Roshan 2026-12-30 04:20Z | | The old workspace and its copies are also searched for the data of an app that moved out (TA-R18). From `team-apps/1-own-place.md`. |
