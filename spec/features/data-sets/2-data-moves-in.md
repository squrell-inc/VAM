---
feature: data-sets
code: DS (DS2 uses DS-R200 to DS-R299)
lane: feat/data-sets
phase: DS2
title: Data moves in
status: shipped   # the firecracker scenarios run first in the release PR
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator on 2026-12-24 20:06Z, with the recommended answers and all 16 items of "Beyond the design", under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T20:06:44Z
design: https://claude.ai/artifact/GaqZKrjPmamacFXwAtWtUy (sections 2 to 8, phase DS2); repo copy design/data-sets.md
owner_page: https://claude.ai/artifact/5XSewbQpN74WCXs875KGC4
tracker: .cursor/workstreams/data-sets.md
repos:
  - VAM           # vam-storage, vam-orchestrator, vam-e2e, e2e/, docs/
new_routes: []
changed_routes:
  - POST /v1/pages/{pageId}/calls             # new refusal 503 `app_data_unavailable`; `durable` means "on disk in the history"
  - GET /v1/pages/{id}                        # the page picture comes from the history
  - POST /v1/page-templates/{pageId}/copy     # the copy gets its own empty history
  - GET /v1/workspaces/{id}/files             # data folders are listed from the history
  - GET /v1/workspaces/{id}/files/{path}      # and downloaded from it
  - PUT /v1/workspaces/{id}/files/{path}      # refused inside a data folder
depends_on_specs:
  - 1-history-file.md (DS1): every call to the history file. DS2 adds five things to it, see "Added to DS1's library".
  - app-data-2-data-folder.md (5c): DF-R1 to DF-R31, today's rules. The table "What happens to today's rules" lists the ones that change.
locked_decisions_relied_on:
  - App data leaves the workspace's saved files, with no uploads into the data folder and no way back to an older VAM (design sections 7 and 9).
  - VAM never starts the app with empty data because something is broken (design section 6).
  - Only a frozen image is trusted (`crates/vam-runtime/src/freeze.rs`); no new message between VAM and the machine (design section 4).
---

# DS2: Data moves in

Line numbers are VAM `4e21271`. Planned tests are in crate `vam-orchestrator` (`src/`) unless marked (storage).
"HEAD" is a workspace's current saved files. "History" is an app's file `data-sets/<id>.db` from DS1.
"Register" is the table `data_sets`. "Holds version N" means the machine's data folder started from, or last saved as, version N.

## Intent

An app's data moves out of HEAD into its own history. Every start, press, end, park, publish, copy and page picture
then uses the history. The person sees the same app and the same data. Two proofs carry the phase:
**a move cut off at any moment loses nothing (DS-R209), and the old copy is untouched until version 1 is on disk and equal file by file (DS-R206, DS-R208).**

## Out of scope

- Routes to list, look, go back and delete, the owner's notice, the label "failed press": DS3.
- Daily thinning, the 2 GB cap, removing old copies, deleting the history of a deleted app or workspace: DS4.
- "Saved" and "Not saved" in Squrell App: DS5.
- Repairing a damaged history. An unpublished app's folder stays ordinary files, as today.

## Who is right: the register

One new module, `data_sets.rs`, holds the register, the move and the one function that makes a data set. Columns as in design section 3.

| Register | History | HEAD | The truth |
|---|---|---|---|
| Row | There | With or without the folder | The history. HEAD's copy is ignored everywhere |
| Row | Missing or damaged | Any | None. State `unreadable`, presses refused (DS-R228) |
| No row | None | Has the folder | HEAD. The next start moves it |
| No row | There | Any | Decided by DS-R210, never "empty" |

## The move, step by step

| Step | What | If cut off here |
|---|---|---|
| 1 | Take the workspace's write lock, with no other session on it. Clear unfinished work of an earlier move | Nothing changed |
| 2 | Copy the folder's files out of HEAD into `data-sets/work/` (host only), checking every chunk | HEAD untouched. Do it again |
| 3 | DS1 create: version 1, cause "moved in" | HEAD untouched. DS-R210 decides |
| 4 | Rebuild version 1 and compare it with HEAD's list, file by file | As 3 |
| 5 | Take `HEAD.lock`. Is HEAD still the one from step 2? If not, let go and start again at 2 | As 3 |
| 6 | Write the row and force it to disk | A lost row: as 3. A kept row: the history is right, step 7 is finished later (DS-R211) |
| 7 | Write HEAD without the folder, force the list and HEAD to disk, let `HEAD.lock` go | Old HEAD or new HEAD. The row is right in both |

Step 6 needs its own forced write. The database runs with `synchronous = NORMAL` (`workflow.rs:483`), so a power cut can take back a row
that was already written. Step 5 needs `HEAD.lock` because an upload writes HEAD without looking at the write lock (`workspace_write.rs:88`).

## `app-data.json` (host only, beside the session)

New shape, with a format number. Per folder: data set id, folder, the version the session holds, the turn round of the last save with its run id, and
`saving`: the number, run and round of a save that has begun. A file with no format number is the old shape (`app_data_state.rs`), from a session an older VAM started.

## Requirements

### The register

**DS-R200** WHEN vamd starts THE SYSTEM SHALL have the table `data_sets` with the fields of design section 3, `page_id` unique, and leave every other table as it was.
Proves: data_sets::tests::the_table_is_added_to_an_old_database_and_nothing_else_changes
Status: met

**DS-R201** WHEN a data set is made THE SYSTEM SHALL use the page id as its id, take owner and Space from the page, and store the folder relative to the workspace, so that a history without a row can always be matched to its page.
Proves: data_sets::tests::the_id_is_the_page_id_and_fits_the_history_file_rule
Status: met

**DS-R202** WHEN a page has a row THE SYSTEM SHALL take its data only from the history, whatever HEAD, an old manifest or an old disk image holds.
Proves: data_sets::session_tests::an_old_copy_in_head_is_never_used_once_there_is_a_row; the-app-page-and-files-show-the-newest-data
Status: met

**DS-R203** WHEN a row's page no longer exists THE SYSTEM SHALL leave the row and the history alone and ignore them for starts, saves, HEAD and overlaps, so an app published again at the same path works and gets its own data set.
Proves: data_sets::tests::the_row_of_a_deleted_page_counts_for_nothing; an-app-deleted-and-published-again-starts-with-its-own-data
Status: met

**DS-R204** WHEN an app is published and its data folder is the same as, inside or around the folder of another app's data set in that Space THE SYSTEM SHALL refuse with `manifest_invalid` at `/dataFolder`; two older apps that overlap are not refused, the older page is moved, and the other gets no data set, keeps its files where they are (in the first app's history as far as they lie in its folder, else in HEAD), writes event `app_data_move_failed`, reason `overlap`, and has its presses refused (DS-R228) until it is published with another folder.
Proves: page_publish::tests::an_overlapping_data_folder_is_refused; data_sets::tests::of_two_overlapping_apps_the_older_page_moves_and_no_file_is_lost
Status: met

### The move

**DS-R205** WHEN a session starts in a Space, before its files are laid out, THE SYSTEM SHALL move every published app that has a data folder in its page version and no row, by the steps above, under the write lock that session then keeps; an app with no such folder in HEAD (a template copy, or one that never wrote) SHALL get an empty version 1, cause "new app".
Proves: data_sets::tests::the_first_start_moves_every_app_of_the_space; data_sets::tests::an_app_that_never_wrote_gets_an_empty_version_1; data_sets::tests::the_app_sees_the_same_names_and_bytes_after_the_move
Unproven: end to end. A test node of this VAM never has an unmoved app, so no scenario can show the first start after an upgrade. Checked by hand on a copy of real data before release.
Status: met

**DS-R206** WHEN version 1 is written THE SYSTEM SHALL rebuild it from the history and go on only if it has exactly HEAD's names, sizes and bytes for that folder, with rights compared as 755 or 644 and without the entries DS-R8 leaves out.
Proves: data_sets::tests::version_1_is_compared_file_by_file_with_head; data_sets::tests::one_different_byte_name_or_right_stops_the_move_and_head_stays; data_sets::tests::old_rights_like_0600_do_not_stop_a_move
Status: met

**DS-R207** WHEN an upload lands during a move THE SYSTEM SHALL either have it in version 1 or refuse it, never accept it and lose it: the move checks HEAD again under `HEAD.lock`, and an upload takes the same lock and looks at the register inside it.
Proves: data_sets::tests::an_upload_between_the_copy_and_the_cut_restarts_the_move; workspace_write::tests::an_upload_waits_for_the_head_lock (storage)
Status: met

**DS-R208** WHEN a move changes HEAD THE SYSTEM SHALL first have version 1 on disk and equal (DS-R206) and the row forced to disk, and until then not change HEAD, its list, its chunks or its template.
Proves: data_sets::tests::the_order_is_history_compare_row_sync_head (a hook at every step); data_sets::tests::head_and_its_list_are_byte_equal_until_the_row_is_on_disk
Unproven: a real power cut. The order and the calls that force to disk are checked, not the disk.
Status: met

**DS-R209** WHEN a move is killed at any moment THE SYSTEM SHALL, at the next start, give the app exactly the data HEAD had before the move, once, with no version made twice.
Proves: a_killed_move_loses_nothing (tests/data_move_kill.rs: 200 random kills, and one kill after each step)
Status: met

**DS-R210** WHEN a history exists for a page with no row THE SYSTEM SHALL decide by this table, and never delete a history file.
Proves: data_sets::tests::a_history_without_a_row_is_kept_or_made_again_by_the_table
Status: met

| The history | HEAD | Do |
|---|---|---|
| More than one version | Any | Take it back: write the row |
| Only version 1 | No such folder, or equal | Take it back |
| Only version 1 | Different | Set that file aside as `<id>.aside-<time>` and move again from HEAD |
| Damaged | Any | Write the row, state `unreadable`. It may hold newer data than HEAD, so an admin decides. HEAD lets go of the folder as for any row; the list it had before keeps the old copy, so DS4 must keep the old lists and chunks of a Space with an `unreadable` data set |
| A newer format | Any | Write the row, state `unreadable` |

**DS-R211** WHEN a row exists and HEAD still has the folder THE SYSTEM SHALL finish step 7 before the next session's files are laid out.
Proves: data_sets::tests::a_start_finishes_the_cut_before_it_reads_head
Status: met

**DS-R212** WHEN DS2 moves, saves or ends anything THE SYSTEM SHALL delete no old manifest and no chunk.
Proves: data_sets::tests::every_old_manifest_still_opens_after_the_move
Status: met

**DS-R213** WHEN a move fails (disk full, a chunk missing, not equal) THE SYSTEM SHALL leave no row and HEAD as it was, write event `app_data_move_failed` with the reason, start agent runs with the folder as ordinary files, refuse presses (DS-R228), and try again at the next start.
Proves: data_sets::tests::a_failed_move_leaves_head_and_no_row; app_call::tests::a_press_on_an_app_that_could_not_move_is_refused
Status: met

**DS-R214** WHEN vamd runs without its database (`degraded_store`, `bin/vamd.rs`) THE SYSTEM SHALL move nothing, make, change or delete no history, and, if `data-sets/` holds any history, start no machine and say why, because an empty register there does not mean "no data sets". With the marker of an unfinished restore, vamd SHALL not run without its database either, but exit (DS7, DS-R703).
Proves: data_sets::tests::the_fallback_store_moves_and_deletes_nothing; data_sets::session_tests::the_fallback_store_starts_no_machine_over_moved_data
Status: met

**DS-R215** WHEN a data folder is refused today (DF-R4: not valid, outside the app, a link) THE SYSTEM SHALL make no data set and treat it as ordinary files, as today.
Proves: data_sets::tests::a_refused_or_linked_folder_is_not_registered; a-data-folder-outside-the-app-folder-is-not-kept
Status: met

### Starting a machine

**DS-R216** WHEN a session starts THE SYSTEM SHALL put the newest version of every data set of the Space into its folder, on both backends, and write `app-data.json` with the version numbers, before the machine runs.
Proves: workspace::tests::a_start_puts_the_newest_version_in_on_both_backends (storage); a-vamd-restart-keeps-app-data-from-its-last-checkpoint
Status: met

**DS-R217** WHEN the data is put into a disk image THE SYSTEM SHALL read the folder back from the image and compare it with the version before the machine boots; if it doesn't fit or differs it SHALL build the image again from all files, sized for them; if that fails the start fails with its reason.
Proves: workspace::ext4_image_tests::the_folder_in_the_image_equals_the_version (storage; names with spaces and quotes, 10,000 files, 300 MB); workspace::ext4_image_tests::a_write_that_reports_success_but_wrote_nothing_is_caught (storage)
Status: met

Do not use `overlay_dir` (`disk.rs:404`). It has no caller. Its `write` has the two paths the wrong way round and `rm -r` is not a `debugfs` command.
Both failures end with exit code 0 (tried with e2fsprogs 1.47.0), so the app would start with no data and no error.

**DS-R218** WHEN a disk template is kept for a workspace that has a data set THE SYSTEM SHALL install it before app data is put in and never from a used machine's image (`commit`, `finish_end`), and SHALL not use a template made before the move.
Proves: workspace::ext4_image_tests::no_template_holds_app_data (storage; after a start, an end, a snapshot and a move); an-app-on-a-reused-template-shows-the-newest-data
Status: met

**DS-R219** WHEN the newest version has no files THE SYSTEM SHALL start the machine without the folder, as today, and take a folder that is still missing at a save as "unchanged".
Proves: data_sets::session_tests::an_empty_version_and_a_missing_folder_are_the_same; a-template-copy-starts-with-an-empty-data-folder
Status: met

### A press

**DS-R220** WHEN a machine asks to save after a press and a data folder changed THE SYSTEM SHALL add a version from the frozen image with cause "press", the caller, the press id and the page version, and answer the machine only when it is on disk. A save after a prepare that ran missing changes has cause "tables changed" (FA-R76).
Proves: app_data::press_tests::a_press_adds_one_version_with_caller_press_and_app_version; an-app-call-reply-says-durable-after-the-checkpoint; a-press-while-a-run-waits-for-approval-is-kept
Unproven: on a microVM in the build thread (no KVM). The image path is tested on images made with `mke2fs`; the firecracker scenarios cover it at release.
Status: met

**DS-R221** WHEN a press answers `ok` THE SYSTEM SHALL set `durable` true only if the pressed app's own data folder is on disk in its history, also when nothing changed; false if it isn't, or if the app has no data folder (DF-R14).
Proves: app_call::tests::durable_speaks_for_the_pressed_app_only; a-data-folder-over-its-limit-is-not-durable
Contract: POST /v1/pages/{pageId}/calls, 200
Status: met

**DS-R222** WHEN one freeze changed the data of several apps in the Space THE SYSTEM SHALL give each its own version with the same press id, and a data set that can't be saved SHALL not stop the others.
Proves: app_data::press_tests::two_changed_apps_get_a_version_each; app_data::press_tests::one_damaged_history_does_not_stop_the_other
Status: met

**DS-R223** WHEN a save after a press is over 256 MiB, 10,000 entries or 5 seconds THE SYSTEM SHALL add no version, and a read that was given up at 5 seconds SHALL never add one later, because the machine runs again.
Proves: app_data::press_tests::a_read_given_up_at_the_limit_never_becomes_a_version; app_data::press_tests::the_limits_cover_all_folders_together
Status: met

**DS-R224** WHEN a session saves while the newest version is not the one it holds THE SYSTEM SHALL add nothing, set `not_saved` with reason `version_moved`, and write the event of DF-R12.
Proves: data_sets::session_tests::an_old_machine_can_never_save_over_newer_data
Status: met

**DS-R225** WHEN vamd stops between a saved version and the note of it in `app-data.json` THE SYSTEM SHALL know the version as its own by the `saving` entry written before the save, and not as someone else's.
Proves: data_sets::session_tests::a_save_cut_before_its_note_is_recognised (killed at that point); data_sets::session_tests::a_newer_version_from_elsewhere_is_not; data_sets::kill_tests::a_killed_save_of_a_press_is_whole_or_not_there
Status: met

**DS-R226** WHEN a save after a press fails THE SYSTEM SHALL keep the last version, set state `not_saved` with reason and time, and try again at the next press or end, and the first save that works SHALL set `safe`.
Proves: data_sets::session_tests::not_saved_becomes_safe_after_the_next_good_save; app_call::tests::a_press_nobody_saved_is_shown_as_not_saved; a-press-that-was-not-saved-is-saved-by-the-next-one
Status: met

**DS-R227** WHEN two saves, a save and an end, or a save and a publish meet in one session THE SYSTEM SHALL let them go one after the other, and an end SHALL close the gate first (`AppDataGate::seal`), so no save follows it.
Proves: data_sets::session_tests::a_press_a_publish_and_an_end_at_once_lose_no_version
Status: met

**DS-R228** WHEN an app's history is unreadable or its move failed THE SYSTEM SHALL refuse its presses with 503 `app_data_unavailable` and a reason (`unreadable`, `newer_format`, `move_failed`, `overlap`), not run the handler, and let other apps in the Space work.
Proves: app_call::tests::a_press_on_unreadable_data_is_refused_and_runs_nothing; an-app-with-damaged-data-refuses-presses-and-the-agent-still-works
Contract: POST /v1/pages/{pageId}/calls, 503
Status: met

**DS-R229** WHEN a run starts in a Space with an unreadable history THE SYSTEM SHALL start it with only a file `DATA_UNAVAILABLE.txt` in that folder, which tells the agent that the app's data exists but can't be read and that nothing written here is kept, write event `app_data_unreadable` on the run, and save nothing that is written there, neither to the history nor to HEAD.
Proves: session_end::data_set_end_tests::nothing_written_over_unreadable_data_is_kept; an-app-with-damaged-data-refuses-presses-and-the-agent-still-works
Status: met

### Every kind of end

| End | Data comes from | Other files, as today |
|---|---|---|
| Clean end, idle app machine | The session's folder, if changed. Cause "agent edit", who is the run; for an app machine the last press that wasn't saved | The live files |
| Stop, dead guest, park, vamd restart with a running run | The newest complete turn commit's own copy, only if its round is higher than the last save's in the same run. A save from another run, or none, counts as older | That turn commit |
| Dead tree of a paused or ended run | The same rule as a stop | The live files |
| Dead app machine with no run | Nothing. The last save counts | The live files |

**DS-R230** WHEN a session ends THE SYSTEM SHALL save app data by the table above first and move HEAD second, so a cut between the two loses nothing and doing it again adds no second version.
Proves: session_end::data_set_end_tests::the_version_is_saved_before_head_moves; session_end::data_set_end_tests::an_end_done_twice_adds_one_version; data_sets::kill_tests::a_killed_end_adds_its_version_once; an-agents-edit-of-app-data-is-kept-when-its-run-ends
Status: met

**DS-R231** WHEN a session is stopped THE SYSTEM SHALL keep every saved press, also those after the last turn commit, roll back the other files, and write `app_data_kept` as DF-R31 does.
Proves: session_end::data_set_end_tests::a_stop_keeps_saved_presses_and_rolls_back_the_rest; app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back; a-data-folder-named-mid-session-is-not-kept
Status: met

**DS-R232** WHEN a guest died THE SYSTEM SHALL never save app data from its live image or folder.
Proves: session_end::data_set_end_tests::a_dead_guests_live_folder_is_never_a_version; app-data-survives-a-guest-crash-from-its-last-checkpoint (firecracker); a-killed-microvm-keeps-every-press-that-said-saved (firecracker)
Status: met

**DS-R233** WHEN a parked session is settled a second time (`end_parked_on_host`) THE SYSTEM SHALL add no version from its old turn commit, because the last save's run and round are recorded with the park.
Proves: session_end::data_set_end_tests::ending_a_parked_run_twice_adds_nothing; session_end::data_set_end_tests::a_follow_up_run_on_the_same_machine_keeps_its_own_edits (a save at round 7 of the first run, a stop at round 2 of the second)
Status: met

**DS-R234** WHEN a turn commit is taken on the process backend THE SYSTEM SHALL keep a host-only copy of the data folders beside the session, for the newest complete turn and at most two pending ones, because the turn's manifest no longer holds them.
Proves: turn_commit::tests::app_data_commit::a_process_turn_keeps_its_data_copy_and_prunes_old_ones
Status: met

**DS-R235** WHEN anything writes a HEAD or a turn manifest (end, stop, `commit_at_manifest`, upload, apply, send back, `restore_head_from_snapshot_if_missing`, `POST` snapshot) THE SYSTEM SHALL leave out the folders of the Space's data sets, by the register and not by the session's file.
Proves: data_sets::session_tests::no_head_writer_puts_app_data_back (one case per writer)
Status: met

**DS-R236** WHEN an end writes its summary into the conversation THE SYSTEM SHALL list no data file as dropped or rolled back, and copy none to `kept/<id>/rolled-back/`.
Proves: session_end::data_set_end_tests::data_files_are_in_neither_list; app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back
Status: met

**DS-R237** WHEN the save at an end fails THE SYSTEM SHALL still commit the other files, set `not_saved`, and move the session's files to `kept/` instead of removing them.
Proves: session_end::data_set_end_tests::a_failed_save_at_the_end_keeps_the_session_files
Status: met

**DS-R238** WHEN the data folder was removed or turned into a link and its newest version has files THE SYSTEM SHALL add no version, set `not_saved`, and bring the folder back at the next start.
Proves: session_end::data_set_end_tests::a_removed_folder_comes_back; an-agent-that-deletes-the-data-folder-does-not-delete-the-data
Status: met

**DS-R239** WHEN data is saved at an end, from a turn copy or by the move THE SYSTEM SHALL not apply the limits of DS-R223, so an app that is over them today still moves and keeps its data.
Proves: data_sets::session_tests::a_folder_over_the_press_limits_moves_and_ends
Status: met

### Machines that sleep

**DS-R240** WHEN a machine is put to sleep between runs or parked THE SYSTEM SHALL record with its snapshot the version numbers and the last saves' runs and rounds as they are after the settle, and wake it only if they equal the newest versions; otherwise, or when an old record has none, it SHALL start cold as for a moved HEAD.
Proves: suspend::tests::a_machine_with_older_data_is_not_woken; suspend::tests::a_record_without_versions_is_not_woken; a-follow-up-after-a-press-does-not-wake-an-old-machine (firecracker)
Status: met

**DS-R241** WHEN a sleeping machine wakes on its kept disk THE SYSTEM SHALL write `app-data.json` from the snapshot's record and not from the start's fresh copy.
Proves: manager::tests::a_woken_session_holds_the_versions_of_its_own_disk
Status: met

**DS-R242** WHEN VAM checks that a machine's files equal its last turn commit (`live_files_hash`) THE SYSTEM SHALL leave the data folders out of both and compare each with the version the session holds.
Proves: manager::tests::a_data_only_change_is_saved_and_does_not_block_the_sleep
Status: met

### Publishing and copying

**DS-R243** WHEN an app with a data folder is published and has no row THE SYSTEM SHALL make its data set from this session's newest complete turn commit, or if it has none from the files the session started with, cause "new app" (an app published before: "moved in"), with the row forced to disk as in the move, and a missing folder SHALL become an empty version 1.
Proves: page_publish::tests::a_new_app_gets_version_1_from_its_own_sessions_commit; page_publish::tests::another_sessions_older_commit_is_never_used
Status: met

**DS-R244** WHEN a data set is made while its session runs THE SYSTEM SHALL let that session use it at once, so the first press in the same chat is saved.
Proves: a-press-in-the-chat-that-published-the-app-is-kept
Status: met

**DS-R245** WHEN making a data set at a publish or copy fails THE SYSTEM SHALL still publish, write `app_data_move_failed`, and make it at the next start.
Proves: page_publish::tests::a_failed_data_set_never_fails_the_publish
Status: met

**DS-R246** WHEN an app is published again with another data folder THE SYSTEM SHALL change the folder in the row and then in `app-data.json`, add no version itself, keep the history, and let the next press or end save the new folder's files on top; if none comes, the next start puts the newest version into the new folder. It SHALL refuse with `manifest_invalid` at `/dataFolder` ("move the app's data there first") when the newest version has files and the new folder has none; with no data folder it SHALL leave the row as it is.
Proves: page_publish::tests::a_renamed_data_folder_keeps_the_history; page_publish::tests::a_press_saved_before_a_rename_stays_the_newest; page_publish::tests::a_renamed_but_empty_data_folder_is_refused
Status: met

**DS-R247** WHEN a template is copied THE SYSTEM SHALL give the copy its own data set with an empty version 1 and none of the template's data.
Proves: page_publish::tests::a_copy_has_its_own_empty_history; a-template-copy-starts-with-an-empty-data-folder
Contract: POST /v1/page-templates/{pageId}/copy, 200
Status: met

**DS-R248** WHEN a publish checks an app's snapshot file THE SYSTEM SHALL read it from the same turn as the other files, on the process backend from the copy of DS-R234.
Proves: page_publish::tests::the_snapshot_is_checked_from_the_turns_data_copy; a-bad-later-snapshot-keeps-the-last-good-one
Status: met

**DS-R249** WHEN an app is published from a microVM THE SYSTEM SHALL list it in `GET /v1/pages?kind=app`, as on the process backend.
Proves: page_publish::tests::an_app_published_from_an_image_copy_is_listed; app-data-survives-a-guest-crash-from-its-last-checkpoint (firecracker)
Cause, found by reading the code: a turn's image copy goes with its session, so an app written in one run and published in the next had nothing to be read from and was refused. A publish now falls back to HEAD.
Unproven: on a real microVM. The scenarios above and below run first in the release PR.
Contract: GET /v1/pages, 200
Status: met

### Background agents

**DS-R250** WHEN a background job gets its copy of a workspace THE SYSTEM SHALL put the newest version of each data set into it as ordinary files, make no data set in it, also when its agent publishes an app there, and give it only the note of DS-R229 if the history is unreadable.
Proves: background::tests::a_copy_has_todays_data_and_no_data_set; a-background-agent-sees-todays-app-data
Status: met

**DS-R251** WHEN a background job is reviewed or applied THE SYSTEM SHALL ignore every path under the main Space's data folders, also a folder the copy's own `page.json` newly names for that app.
Proves: background::tests::test_data_is_not_in_the_review; background::tests::apply_never_brings_test_data; applying-a-background-job-leaves-app-data-alone
Status: met

**DS-R252** WHEN a background job is sent back for changes THE SYSTEM SHALL keep the copy's own data folder as the agent left it.
Proves: background::tests::sending_back_keeps_the_copys_data
Status: met

### Reading and uploading

**DS-R253** WHEN an app page opens with no machine THE SYSTEM SHALL draw it from the newest version's snapshot file, and keep the last good picture if that file is bad or the history is unreadable (DF-R23, DF-R24).
Proves: page_publish::tests::the_picture_comes_from_the_newest_version; the-app-page-and-files-show-the-newest-data
Contract: GET /v1/pages/{id}, 200
Status: met

**DS-R254** WHEN files are listed or downloaded THE SYSTEM SHALL show a data folder from its newest version with today's paths, size limit and hidden names, and answer 503 for a file in an unreadable one, never "not found".
Proves: api::workspace_files::tests::data_files_come_from_the_history; the-app-page-and-files-show-the-newest-data
Contract: GET /v1/workspaces/{id}/files and /files/{path}, 200, 503
Status: met

**DS-R255** WHEN a file is uploaded to a path that is, or is inside, a data folder THE SYSTEM SHALL refuse with 400 as it does for `.vam/`, say that the folder belongs to the app, and change nothing.
Proves: api::workspace_files::tests::an_upload_into_a_data_folder_is_refused; an-upload-into-an-apps-data-folder-is-refused
Contract: PUT /v1/workspaces/{id}/files/{path}, 400
Status: met

**DS-R256** WHEN an event, log line or error of DS2 names a problem THE SYSTEM SHALL give page id, folder, version number and reason, never a file name or a byte of app data.
Proves: data_sets::session_tests::events_and_logs_never_show_app_data
Status: met

### Upgrade and the daily job

**DS-R257** WHEN a session that an older VAM started (old `app-data.json`) is still there after the upgrade THE SYSTEM SHALL end it by today's rules (DF-R15 to DF-R19), make no data set in it, answer presses into it with 429 `app_busy`, and move its apps at the next start.
Proves: session_end::data_set_end_tests::an_old_session_ends_by_the_old_rules_then_moves; app_call::tests::a_press_into_an_old_session_is_busy
Unproven: end to end, no scenario can run two VAM versions.
Status: met

**DS-R258** WHEN 24 hours by the clock have passed since the last finished daily job, or none ever ran, THE SYSTEM SHALL move the apps that are left, one Space at a time, soon after a start too, so a node that restarts every day still does it.
Proves: data_sets::session_tests::the_daily_job_runs_on_a_node_restarted_every_day
Status: met

**DS-R259** WHEN the daily job comes to a Space that has a live, sleeping or parked session, a reservation, a starting run or a waiting press, or that is a background copy, THE SYSTEM SHALL skip it until the next time.
Proves: data_sets::session_tests::the_daily_job_skips_a_space_in_use
Status: met

**DS-R260** WHEN the daily job holds a Space THE SYSTEM SHALL let only one of two callers take the write lock, not let `reclaim_stale_workspace_lock` take it from a job that still runs, clear it after a crash, and let a run start in that Space wait until it is done, let a press wait 15 seconds and then answer 429 `app_busy`, and never hold up other Spaces.
Proves: workspace::tests::two_callers_never_both_take_the_write_lock (storage); data_sets::session_tests::a_start_during_the_daily_move_waits_for_that_space_only; data_sets::session_tests::a_lock_left_by_a_dead_job_is_cleared
Status: met

## Added to DS1's library (`history_file.rs`)

| Addition | For |
|---|---|
| A checked read of one file, and the file list of a version | DS-R253, DS-R254 |
| A save that names the version it builds on and answers "moved" when it isn't the newest | DS-R224 |
| A last question to the caller before the save is final | DS-R223 |
| Set a history file aside; count versions without reading blocks (DS1's list does this) | DS-R210 |
| Create with no files, without a folder to read | DS-R219, DS-R243, DS-R247 |

Each gets unit tests beside DS1's and a row in DS1's Spec changes.

## What happens to today's rules

| Rule | Now |
|---|---|
| DF-R1, R2, R4, R6, R7, R10 to R14, R21, R22, R24, R26 to R28, R30, R31 | Stay. For the limits see DS-R239 |
| DF-R3, R29 (folders from HEAD, shape of `app-data.json`) | Change: from the register, and the new shape above |
| DF-R23, R25 (page picture) | Change: from the history (DS-R253) |
| DF-R5 (folders fixed at the start) | Changes: from the register, and a publish in the session adds one (DS-R244) |
| DF-R8, R9, R20 (copy into the chunk store) | Replaced by a version. The code stays for DS-R257 |
| DF-R15 to R19 (ends) | Replaced by DS-R230 to R238. The code stays for DS-R257 |

## Tests to add

- `tests/data_move_kill.rs`: a real child process moves a real HEAD (files of 0 bytes, 4 KiB, 4 KiB + 1 and 8 MB, old rights, names with spaces) with a real database.
  200 kills after a random wait, and one after each step of the move. After each, a second process starts the Space, and names, bytes and version count must be right.
  Until the row exists, HEAD, its list and its chunks must be byte-equal to a copy made before. The test fails if any step was never hit, and prints its seed.
- `data_sets/kill_tests.rs` kills a session end and a press save in the same way (DS-R225, DS-R230).
- Images are made and read with e2fsprogs, without a boot. The test fails, not skips, when `mke2fs` or `debugfs` is missing in CI (today's skip, `disk.rs:565`).
- One new e2e step, `damage-app-data: {}`, flips bytes in the history file, as `remove-snapshot` removes a snapshot.
- **What no test here proves:** a power cut, and the first upgrade of a node with real data. Before the release: move a copy of real data and compare.

## Scenarios to add or change

VAM `e2e/scenarios/` (process), new:
- `a-press-in-the-chat-that-published-the-app-is-kept`
- `a-press-that-was-not-saved-is-saved-by-the-next-one`
- `a-press-while-a-run-waits-for-approval-is-kept` (added by the fix of 2026-12-25)
- `an-agents-edit-of-app-data-is-kept-when-its-run-ends`
- `an-agent-that-deletes-the-data-folder-does-not-delete-the-data`
- `an-app-with-damaged-data-refuses-presses-and-the-agent-still-works`
- `an-app-deleted-and-published-again-starts-with-its-own-data`
- `the-app-page-and-files-show-the-newest-data`
- `an-upload-into-an-apps-data-folder-is-refused`
- `a-background-agent-sees-todays-app-data`
- `applying-a-background-job-leaves-app-data-alone`

VAM `e2e/scenarios/` (firecracker), new, `pending` until the release PR's microVM job, where they must pass before the merge to main:
- `a-killed-microvm-keeps-every-press-that-said-saved`
- `an-app-on-a-reused-template-shows-the-newest-data`
- `a-follow-up-after-a-press-does-not-wake-an-old-machine`

Changed: `app-data-survives-a-guest-crash-from-its-last-checkpoint` goes from `pending` to `active` (DS-R249).
The other eight app data scenarios stay as they are and must stay green, `a-data-folder-named-mid-session-is-not-kept` too: its app is not published again, so the second folder is still ordinary files.

Docs in the same phase: `storage/turn-commits.md`, `telemetry/event-catalog.md` (`vam.v1.workspace.app_data_moved`, `app_data_move_failed`, `app_data_unreadable`), `orchestrator/overview.md`.

## Hand-off

- **DS3:** `not_saved` and `unreadable` with reason and time are in the row, and the notice reads them. A failed press is saved as "press"; label it from its press row by press id. Going back must refuse while a machine sleeps or change the newest version, which DS-R240 then sees.
- **DS4, and before any release:** deleting an app or a workspace leaves the history on disk after DS2, where today the workspace's files go. **DS2 must not be released without DS3's delete and DS4's cleanup.**
- **DS4, places that still hold app data:** old manifests and the chunk store (also from background copies), `cache/files_v2/`, `kept/`, `templates/`, sleeping machines' disks, `snapshots/<id>/disk.ext4`, `sessions/<id>/turns/`, rows whose page is gone, `data-sets/*.aside-*`. DS4 adds its cleanup to the job of DS-R258.
- **DS5:** `durable: false` also means "this app has no data folder". Don't show "Not saved" for those. `app_data_unavailable` needs its own text.
- **Release note:** no way back to an older VAM. The first start of each workspace with an app takes longer and needs free disk of about three times the app's data.

## Beyond the design

1. Presses that failed are saved with cause "press" (the machine asks before it answers).
2. New refusal code `app_data_unavailable` and three events.
3. The limits bind presses only (DS-R239), as today.
4. Rights are 755 or 644 after the move. On the process backend an app file with other rights, like 0600, changes.
5. Overlapping data folders are refused at publish. Of two older apps that overlap, the newer one's buttons stop working until it is published with another folder (DS-R204).
6. A renamed data folder starts from the files the agent moved there, and a publish that renames it without moving them is refused (DS-R246).
7. A press into a session from an older VAM is busy (DS-R257).
8. An agent in a Space with a damaged history finds only a note in the folder, `DATA_UNAVAILABLE.txt` (DS-R229).
9. Uploads take `HEAD.lock`, and the write lock is taken in one step (DS-R207, DS-R260). Both close gaps that exist today.
10. The files checksum on a run's receipt no longer covers app data, so the first run after the move shows a changed one with no changed file.
11. When an app machine dies, a press that never said "Saved" is lost, also if it was the app's first one. Today its live files are kept when there is no copy yet (DF-R16).
12. The Files routes answer 503 for a file in an unreadable history (DS-R254).
13. Links and special files, which today's reader already skips, are not moved; the old saved files still have any that were there.
14. An unpublished app's data folder rolls back with the other files on a stop. Today it could be kept when another app's button was pressed in that run.
15. When VAM's database can't be opened and app data was moved, VAM starts no machines. Today it runs on an empty database (DS-R214).
16. The fix for app pages from microVMs (DS-R249), and a new e2e step.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | DS-R232, ends table | approved with the spec | chosen by the coordinator, for Roshan to confirm | none | A press that never said "saved" is lost when the app's machine dies, also the app's first one. Today that one is kept. |
| 2026-12-24 | DS-R214 | approved with the spec | chosen by the coordinator, for Roshan to confirm | none | VAM starts no machines when its database can't be opened and app data was moved. Today it runs on an empty database. |
| 2026-12-24 | DS-R214 | approved with DS7's spec | the coordinator, for Roshan | none | With an unfinished restore, vamd exits instead of using the stand-in database |
| 2026-12-25 | DS-R208, DS-R210 | A | the build, told to the coordinator | the DS2 build | A damaged or newer history without a row gets its row, state `unreadable`, and HEAD lets go of the folder, as the table says. Nothing is deleted: the list HEAD had keeps the old copy. DS4 must keep those lists and chunks while the row is `unreadable`. |
| 2026-12-25 | DS-R210, DS-R243 | A | the build | the DS2 build | A publish from a machine's image that finds a history without a row: a lone version 1 is always set aside and made again from the image, whose files are the newer ones (empty if the agent removed the folder); more versions are taken back, an unreadable one gets its row. The publish itself never fails for this (DS-R245). |
| 2026-12-25 | DS-R237 | A | the build | the DS2 build | A set in the register that the session does not hold (a publish was cut off between the two) counts as not saved at the end, so the session's files stay. |
| 2026-12-25 | DS-R204 | A | the build | the DS2 build | On the process backend a publish is also refused when the page itself lies inside another app's data folder, because saved lists leave those files out. |
| 2026-12-25 | none | A | the build | the DS2 build | Inside the node: a turn whose app data can't be copied is not committed; an image publish writes at most 16 MiB and 2,000 files into the machine; the manifest hash of a data save in the machine's log reads `version:N`; new table `data_set_daily_job` and column `run_suspend.app_data`. |
| 2026-12-25 | none | A | the fix, told to the coordinator | the paused-press fix | No requirement changes. DS-R220 and DS-R226 were not met for a press into the machine of a run that waits for an approval: the machine had dropped the run's lease, so VAM refused the save, and nothing noted it. The machine now keeps the lease while its task waits, and a press after which no save began sets `not_saved` with reason `read_failed`. |
| 2026-12-29 | DS-R204 | A | coordinator 2026-12-29 11:36Z | #623 | For an app made of files and an old app in one folder, the refusal names the folder and not `/dataFolder` (FA-R50). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | DS-R220 | B | coordinator 2026-12-29 11:36Z | #623 | A save after a publish's prepare has cause "agent edit" and the run (FA-R38). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | DS-R220 | B | coordinator 2026-12-29 11:52Z | | A save after a prepare that ran missing changes has cause `tables_changed` (FA-R76). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | DS-R220 | B | coordinator 2026-12-29 12:09Z | | An open's prepare saves with cause `tables_changed` or `agent_edit`, by `vam` (FA-R153) |
| 2026-12-30 | DS-R251 | B | Roshan 2026-12-30 04:20Z | | The old workspace and its copies are also searched for the data of an app that moved out (TA-R18). From `team-apps/1-own-place.md`. |
