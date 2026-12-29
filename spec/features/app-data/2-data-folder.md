---
feature: app-data
code: DF
lane: feat/app-data
phase: 5c
title: App data folder
status: verified
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-app-data.md on feat/app-data (sections 2, 3, 4.1 to 4.3, 5, 6, 8 phase 5c, 9); https://claude.ai/artifact/TFPTxXfP69ZgMpBLJkVqxn
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
repos:
  - VAM           # manifest entry, app_data checkpoint, compose on stop and crash, snapshot fields, docs note
new_routes: []
changed_routes:
  - POST /v1/pages/{pageId}/calls             # reply gains `durable`
  - POST /v1/page-templates/{pageId}/copy     # data folder created empty, snapshot fields null
  - GET /v1/pages/{id}                        # app page with no live session renders from `snapshot_manifest`
depends_on_specs:
  - 5b result = go
  - app-data-1-checkpoint-spike.md (5b): kill test and timings; this spec builds only after its go.
  - page-apps-1-page-apps.md (4): `page.json`, `dataFolder` slot, call route, `RunAppHandler`, template copy, server render.
  - artifacts-dashboard-1-store-viewer.md (2a): `pages` record and page-version GET.
locked_decisions_relied_on:
  - Declared data folders keep their newest frozen copy when the rest of the workspace rolls back, deviating from decision 12; approved 8 Dec 09:05Z on condition of the 5b go.
  - Only a frozen image is trusted; "a copy of a filesystem nobody froze is not a commit" (`crates/vam-runtime/src/freeze.rs`).
  - A stop, a guest crash and a vamd restart with a running run end as `Disposition::Stopped` (`session_end.rs:11-15`, `:1164-1168`).
  - Design answers 1, 3, 5 to 9: exempt one data folder; writes outside it follow normal rollback; `app_data` flag on `CommitTurnRequest`; `durable` on lane 4's reply; `snapshot_manifest` and `snapshot_at` on lane 2's page; snapshot kept in the data folder; checkpointed data stays after a stop.
---

# 5c: App data folder

Notes: line numbers are VAM `193165b`. The design names the entry `data.dir` in `app.json`; lane 4's
manifest is now `page.json` with a `dataFolder` slot, so this spec writes the entry there. The 5a leak
fix and external databases are not here.

## Intent

An app's data folder survives a stop, a guest crash and a vamd restart. After each app call the guest
freezes and vamd keeps a copy of only the data folder; on a stop or crash, HEAD is the last turn commit
with the data folder replaced by that copy. The call reply says whether the data is durable.

## Out of scope

- URL secret leak fix (5a); the spike itself (5b); external database connectors (Later).
- Full workspace commit after a write burst, fork rules, encryption of app data at rest (Later).
- New tables, routes, connector types, built-in tools or bridge messages (none in the design).

## Requirements

**DF-R1** WHEN `page_publish` checks an app `page.json` with `dataFolder` THE SYSTEM SHALL accept it only as a relative folder path (such as `data/`, trailing slash optional) of 1 to 4 valid workspace names relative to the app folder, with no `..`, no leading `/` and no `.vam`, else `manifest_invalid` at `/dataFolder`. (A data folder that is a link, or sits under one, is refused at session start by DF-R4: publish checks the path, not the tree.)
Proves: app_data::tests::app_data_rule_accepts_one_to_four_valid_names; app_data::tests::app_data_rule_calls_dot_dot_and_a_leading_slash_outside; app_manifest::tests::a_data_folder_follows_the_one_to_four_names_rule_at_data_folder; app_manifest::tests::each_manifest_rule_names_its_json_pointer; the `page_publish` check reads the same `app_manifest::validate` (page_publish::tests::app_manifest_rule_breaks_are_manifest_invalid_with_a_pointer_and_store_nothing) (vam-orchestrator)
Status: met

**DF-R28** WHEN vamd reads a valid `dataFolder` value THE SYSTEM SHALL normalise it without the trailing slash, so `data/` and `data` name the same folder.
Proves: app_data::tests::app_data_normalising_drops_one_trailing_slash; app_data::tests::app_data_dirs_come_from_every_page_json_normalised_and_sorted (vam-orchestrator)
Status: met

**DF-R2** WHEN an app `page.json` names both `dataFolder` and `snapshot` and the snapshot is not inside the data folder THE SYSTEM SHALL answer `manifest_invalid` at `/snapshot`.
Proves: app_manifest::tests::a_snapshot_must_be_inside_the_data_folder_when_the_app_has_one (vam-orchestrator)
Status: met

**DF-R3** WHEN a session starts THE SYSTEM SHALL read the `dataFolder` entries of the app manifests in HEAD as the session's data folders.
Proves: app_data::tests::app_data_dirs_come_from_every_page_json_normalised_and_sorted; app_data::tests::app_data_start_after_materialize_reads_head (vam-orchestrator)
Status: met

**DF-R29** WHEN the session's data folders are read at start THE SYSTEM SHALL write `{dirs, checkpoint: null}` to `drive9/sessions/<sid>/app-data.json` by atomic rename; a checkpoint there is `{manifest_hash, taken_at_ms, turn_round}`, `turn_round` the newest turn commit round of the run when it was taken.
Proves: app_data_state::tests::app_data_state_round_trips_and_a_missing_file_has_no_data_folders; app_data_state::tests::a_crash_before_the_rename_reads_the_previous_pointer; app_data::tests::app_data_json_is_written_at_start_even_with_no_data_folders (vam-orchestrator)
Status: met

**DF-R4** WHEN a `dataFolder` in HEAD resolves outside its app folder THE SYSTEM SHALL leave it out of `dirs` and write event `vam.v1.workspace.app_data_dir_refused`.
Proves: a-data-folder-outside-the-app-folder-is-not-kept; app_data::tests::app_data_outside_the_app_folder_is_refused_and_left_out; app_data::tests::app_data_a_link_on_the_folder_or_a_parent_is_refused
Status: met

**DF-R5** WHEN a manifest is edited during a session to add or change a `dataFolder` THE SYSTEM SHALL keep the set read at session start until the next session.
Proves: app_data::tests::app_data_set_is_fixed_after_start_until_the_next_session; a-data-folder-named-mid-session-is-not-kept (vam-orchestrator; the scenario is active since wave 6 and green in CI (PR 375, W7))
Status: met

**DF-R6** WHEN the vsock proto is built THE SYSTEM SHALL have `CommitTurnRequest` field `bool app_data = 5` (`proto/vam/v1/vsock_rpc.proto:317-322`).
Proves: turn_commit::tests::commit_turn_app_data_decode (vam-orchestrator)
Status: met

**DF-R7** WHEN a `RunAppHandler` call has run a handler THE SYSTEM SHALL have the guest `syncfs` and freeze through the existing freeze guard, never overlapping a turn commit.
Proves: an-app-call-reply-says-durable-after-the-checkpoint; unit tests: freeze::tests::two_frozen_sections_never_overlap; freeze::tests::a_waiting_section_that_is_dropped_takes_nothing_and_blocks_nothing; pep::tests::a_data_checkpoint_is_asked_between_the_freeze_and_the_thaw_with_app_data_set; app_handler::tests::a_handler_that_ran_is_checkpointed_before_its_answer_returns (vam-runtime; wave 6 wires `RunAppHandler` to `checkpoint_app_data`, the scenario is active and green in CI (PR 375, W7))
Status: met

**DF-R30** WHEN the guest has frozen after a handler run THE SYSTEM SHALL have it send `CommitTurn` with `app_data` true, in an app session or a run's session.
Proves: an-app-call-reply-says-durable-after-the-checkpoint; unit tests: pep::tests::a_data_checkpoint_is_asked_between_the_freeze_and_the_thaw_with_app_data_set; pep::tests::a_failed_freeze_sends_no_data_checkpoint_request; app_handler::tests::a_request_refused_before_the_handler_ran_asks_for_no_checkpoint; app_handler::tests::an_app_session_checkpoints_under_a_lease_with_no_run_and_a_run_session_under_its_own (vam-runtime); turn_commit::tests::app_data_commit::an_app_session_lease_with_no_run_is_accepted_for_a_data_checkpoint; turn_commit::tests::app_data_commit::an_app_session_lease_is_refused_for_everything_but_a_data_checkpoint; turn_commit::tests::app_data_commit::a_lease_with_no_run_is_refused_for_a_session_that_has_a_run_or_is_not_an_app (vam-orchestrator; the scenario is active and green in CI (PR 375, W7))
Status: met

**DF-R8** WHEN vamd gets `CommitTurn` with `app_data` true THE SYSTEM SHALL read only the session's data folders from the frozen image into chunks, answer `manifest_hash` = the subtree manifest, write no turn commit row and ignore `round`.
Proves: turn_commit::tests::app_data_commit::after_a_handler_run_a_commit_answers_the_manifest_hash_and_writes_no_row; turn_commit::tests::app_data_commit::the_directory_backend_reads_the_folders_and_moves_the_pointer; workspace::ext4_image_tests::checkpoint_data_reads_only_the_data_folders_from_the_session_image (vam-orchestrator, vam-storage) (unit-tested; reachable in a real call since wave 6, end to end in an-app-call-reply-says-durable-after-the-checkpoint, active and green in CI (PR 375, W7))
Status: met

**DF-R9** WHEN a checkpoint's chunks are stored THE SYSTEM SHALL then update `checkpoint {manifest_hash, taken_at_ms, turn_round}` in `app-data.json` by atomic rename, so a host crash before it keeps the previous pointer; the base is newer than a checkpoint only when its turn commit round is higher than `turn_round`.
Proves: app_data_state::tests::the_pointer_moves_only_to_a_stored_manifest; app_data_state::tests::a_crash_before_the_rename_reads_the_previous_pointer; app_data_state::tests::the_base_is_newer_only_when_its_round_is_higher (vam-storage); turn_commit::tests::app_data_commit::the_directory_backend_reads_the_folders_and_moves_the_pointer; turn_commit::tests::app_data_commit::a_slow_read_is_answered_at_the_timeout_and_its_late_result_does_not_move_the_pointer (vam-orchestrator) (unit-tested; reachable in a real call since wave 6, end to end in an-app-call-reply-says-durable-after-the-checkpoint, active and green in CI (PR 375, W7))
Status: met

**DF-R10** WHEN an `app_data` commit arrives with no handler run since the last checkpoint THE SYSTEM SHALL refuse it with `FailedPrecondition`.
Proves: turn_commit::tests::app_data_commit::an_app_data_commit_with_no_handler_run_is_refused_with_failed_precondition; turn_commit::tests::app_data_commit::one_handler_run_is_checkpointed_once; app_data::checkpoint_tests::app_data_commit_without_call_has_no_ticket_until_a_handler_ran (vam-orchestrator)
Status: met

**DF-R11** WHEN the session is a process guest (directory backend) THE SYSTEM SHALL copy the data folders from the session tree instead of the image.
Proves: workspace::ext4_image_tests::checkpoint_data_copies_the_data_folders_from_the_session_tree_on_the_directory_backend; manifest::tests::tree_subtrees_copy_only_the_named_folder (vam-storage); turn_commit::tests::app_data_commit::the_directory_backend_reads_the_folders_and_moves_the_pointer (vam-orchestrator) (unit-tested; reachable in a real call since wave 6, end to end in an-app-call-reply-says-durable-after-the-checkpoint, active and green in CI (PR 375, W7))
Status: met

**DF-R12** WHEN a data folder is over `VAMD_APP_DATA_MAX_BYTES` (256 MiB) or `VAMD_APP_DATA_MAX_ENTRIES` (10,000), the read passes 5 s, or the read fails THE SYSTEM SHALL thaw at once, keep the previous checkpoint and write event `vam.v1.workspace.app_data_checkpoint_failed`.
Proves: a-data-folder-over-its-limit-is-not-durable; unit tests (host side, the guest thaw as a library, and wave 6's guest trigger; the scenario is active and green in CI (PR 375, W7), and for an app session with no run the event is written by the call path on the run that published the version, see Spec changes): manifest::tests::tree_subtrees_over_entries_refuse_without_reading_the_rest; manifest::tests::tree_subtrees_over_bytes_refuse_without_reading_the_rest; manifest::tests::image_subtrees_over_entries_stop_the_walk; manifest::tests::image_subtrees_over_bytes_refuse_a_file_before_reading_it; workspace::ext4_image_tests::checkpoint_data_reads_only_the_data_folders_from_the_session_image; turn_commit::tests::app_data_commit::over_a_limit_answers_at_once_keeps_the_pointer_and_raises_the_event; turn_commit::tests::app_data_commit::a_slow_read_is_answered_at_the_timeout_and_its_late_result_does_not_move_the_pointer; daemon::tests::app_data_limits_fall_back_to_the_default_unless_a_positive_number; pep::tests::a_refused_data_checkpoint_still_thaws_and_is_not_durable
Status: met

**DF-R13** WHEN an app call finishes THE SYSTEM SHALL return `durable` true in the call reply if the checkpoint after it succeeded, and false otherwise, the result still returned.
Proves: an-app-call-reply-says-durable-after-the-checkpoint; a-data-folder-over-its-limit-is-not-durable; app_call::tests::the_reply_is_durable_only_when_vamds_own_record_says_the_checkpoint_succeeded; app_call::tests::a_call_the_guest_never_checkpointed_is_not_durable_and_never_reads_the_previous_one (vam-orchestrator; both scenarios are active and green in CI (PR 375, W7))
Contract: POST /v1/pages/{pageId}/calls, 200
Status: met

**DF-R14** WHEN the session has no data folders THE SYSTEM SHALL take no checkpoint and return `durable` false.
Proves: turn_commit::tests::app_data_commit::with_no_data_folders_nothing_is_read_and_the_call_is_not_durable; app_call::tests::an_app_call_with_no_data_folder_is_not_durable (vam-orchestrator)
Status: met

**DF-R15** WHEN a session ends `Stopped` (stop, guest crash, vamd restart with a running run) THE SYSTEM SHALL make HEAD the last turn commit plus host `.vam/`, with each data folder replaced by the newer of its checkpoint and the base's copy.
Proves: app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back; app-data-survives-a-guest-crash-from-its-last-checkpoint; unit tests (host side; a real call makes a checkpoint since wave 6; an app session with no run that dies is settled by DF-R16, see Spec changes): session_end::app_data_end_tests::a_stop_keeps_the_checkpointed_folder_and_rolls_back_the_rest; session_end::app_data_end_tests::a_newer_turn_commit_wins_over_the_checkpoint; session_end::app_data_end_tests::a_restart_with_a_running_run_ends_stopped_keeping_the_checkpointed_folder; session_end::ext4_stop_tests::an_ext4_stop_keeps_the_checkpointed_data_folder_and_rolls_back_the_rest; workspace::directory_backend_tests::a_stop_with_a_data_overlay_composes_the_checkpoint_and_rolls_back_the_rest (vam-orchestrator, vam-storage)
(The microVM scenario app-data-survives-a-guest-crash-from-its-last-checkpoint is pending on the image-backend publish issue lane 4's firecracker scenarios share; the guest-crash path is proved by the unit tests above.)
Status: met

**DF-R31** WHEN a `Stopped` end keeps a data folder from its checkpoint THE SYSTEM SHALL write event `vam.v1.workspace.app_data_kept`.
Proves: app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back; unit tests (event and summary, host side; the scenario is active since wave 6 and green in CI (PR 375, W7)): session_end::app_data_end_tests::a_stop_keeps_the_checkpointed_folder_and_rolls_back_the_rest; session_end::app_data_end_tests::a_restart_with_a_running_run_ends_stopped_keeping_the_checkpointed_folder (vam-orchestrator)
Status: met

**DF-R16** WHEN vamd restarts and finds a dead tree with no running run, or an app session with no run ends because its guest died (guest crash, or no answer to shutdown) THE SYSTEM SHALL commit it live as today but replace each data folder by its checkpoint from `app-data.json` when one exists.
Proves: session_end::app_data_end_tests::a_restart_commits_a_dead_tree_live_with_each_data_folder_from_its_checkpoint; session_end::app_data_end_tests::a_restart_with_no_checkpoint_commits_the_dead_tree_unchanged; workspace::directory_backend_tests::a_live_end_with_a_data_overlay_commits_the_live_tree_with_the_folder_replaced (vam-orchestrator, vam-storage; option B, approved by Roshan 2026-12-09, adds a dead app session ended by vamd while it runs: session_end::app_data_end_tests::a_dead_app_session_commits_the_live_tree_with_each_data_folder_from_its_checkpoint; session_end::app_data_end_tests::a_dead_app_session_with_no_checkpoint_commits_the_live_tree_unchanged; session_end::app_data_end_tests::an_app_session_that_ends_with_its_guest_alive_commits_the_live_data_as_ever; session_end::app_data_end_tests::a_dead_run_session_or_a_session_that_is_not_an_app_is_not_planned_here; session_end::app_data_end_tests::a_dead_app_session_seals_the_gate_so_a_late_checkpoint_cannot_move_the_pointer; the restart cases below drive `settle_dead_trees`, the function a restart calls, with a real `app-data.json`; the scenario a-vamd-restart-keeps-app-data-from-its-last-checkpoint adds the real call, active since wave 6 and green in CI (PR 375, W7)) (unit-tested)
Status: met

**DF-R17** WHEN a session ends cleanly (run done, idle, park, app idle end) THE SYSTEM SHALL commit the live tree, data folders included, as today.
Proves: session_end::app_data_end_tests::a_live_end_with_a_pointer_commits_the_live_data; session_end::app_data_end_tests::a_restart_with_no_checkpoint_commits_the_dead_tree_unchanged (vam-orchestrator; every clean end is `Disposition::Live`, which takes no data overlay; the scenario an-app-call-reply-says-durable-after-the-checkpoint adds the app idle end, active since wave 6 and green in CI (PR 375, W7)) (unit-tested)
Status: met

**DF-R18** WHEN a session ends `Stopped` THE SYSTEM SHALL roll back files written outside the data folders, by the handler or by tools, to the last turn commit.
Proves: app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back; unit tests (host side; the scenarios are active since wave 6 and green in CI (PR 375, W7)): session_end::app_data_end_tests::a_stop_keeps_the_checkpointed_folder_and_rolls_back_the_rest; session_end::ext4_stop_tests::an_ext4_stop_keeps_the_checkpointed_data_folder_and_rolls_back_the_rest (vam-orchestrator)
Status: met

**DF-R19** WHEN a checkpoint subtree cannot be read at the end THE SYSTEM SHALL use the base's data folder, write an event and finish the end.
Proves: manifest::tests::compose_with_unreadable_subtree_falls_back_to_the_base_folder (vam-storage); workspace::directory_backend_tests::an_unreadable_data_checkpoint_keeps_the_base_copy_and_never_fails_the_end (vam-storage); session_end::app_data_end_tests::an_unreadable_checkpoint_falls_back_to_the_base_and_the_end_finishes; session_end::app_data_end_tests::an_unreadable_app_data_json_uses_the_base_and_never_blocks_the_end; session_end::app_data_end_tests::a_restart_with_an_unreadable_checkpoint_commits_the_live_folder_and_raises_the_event (vam-orchestrator; the event is `app_data_checkpoint_failed` with `phase: "end"`)
Status: met

**DF-R20** WHEN storage composes an end THE SYSTEM SHALL offer `WorkspaceManager::checkpoint_data(session, dirs)` and `compose_with_subtrees(base, overlay, dirs)` beside `compose_with_host_dir` (`manifest.rs:237`).
Proves: workspace::ext4_image_tests::checkpoint_data_reads_only_the_data_folders_from_the_session_image; workspace::ext4_image_tests::checkpoint_data_copies_the_data_folders_from_the_session_tree_on_the_directory_backend; manifest::tests::subtree_swap_keeps_outside_paths_and_rolls_back_unnamed_folders; manifest::tests::subtree_swap_drops_base_files_the_checkpoint_deleted; manifest::tests::subtree_names_must_be_plain_relative_paths
Status: met

**DF-R21** WHEN a stop summary is written into the conversation THE SYSTEM SHALL list the kept data folders and the checkpoint time and leave them out of the rolled-back list.
Proves: app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back; unit tests (host side; the scenario is active since wave 6 and green in CI (PR 375, W7)): session_end::app_data_end_tests::a_stop_keeps_the_checkpointed_folder_and_rolls_back_the_rest; thread_recorder::tests::the_end_commit_record_lists_the_kept_data_folders_only_when_there_are_some; workspace::directory_backend_tests::a_stop_with_a_data_overlay_composes_the_checkpoint_and_rolls_back_the_rest
Status: met

**DF-R22** WHEN vamd starts THE SYSTEM SHALL add `snapshot_manifest` TEXT NULL and `snapshot_at` INTEGER NULL (ms) to `pages`.
Proves: unit tests: vam-orchestrator `pages::tests::pages_snapshot_columns_are_nullable_and_upgrade_an_old_table`
Status: met

**DF-R23** WHEN HEAD moves at the end of a session in a Space with app pages THE SYSTEM SHALL read each app's snapshot file from the new HEAD and, if it is a JSON object within lane 4's 1 MiB cap, set `snapshot_manifest` and `snapshot_at`.
Proves: a-bad-later-snapshot-keeps-the-last-good-one; unit test: vam-orchestrator `page_publish::tests::app_snapshot_refresh_a_good_object_sets_both_fields`
Status: met

**DF-R24** WHEN the snapshot file is missing, not JSON or over the cap at that point THE SYSTEM SHALL keep the last good `snapshot_manifest` and `snapshot_at`.
Proves: a-bad-later-snapshot-keeps-the-last-good-one; unit test: vam-orchestrator `page_publish::tests::app_snapshot_refresh_a_bad_later_snapshot_keeps_the_last_good_one`
Status: met

**DF-R25** WHEN lane 2's page-version GET renders an app page with no live session and `snapshot_manifest` is set THE SYSTEM SHALL read the snapshot from `snapshot_manifest`.
Proves: a-bad-later-snapshot-keeps-the-last-good-one; unit test: vam-orchestrator `page_publish::tests::app_snapshot_stored_is_drawn_with_no_live_session_in_place_of_head`
Contract: GET /v1/pages/{id}, 200
Status: met

**DF-R26** WHEN a template is copied THE SYSTEM SHALL create the copy's data folder empty, drop every file under it, and start the copy's `snapshot_manifest` and `snapshot_at` null.
Proves: a-template-copy-starts-with-an-empty-data-folder; unit test: vam-orchestrator `page_publish::tests::template_copy_starts_with_no_data_file_and_null_snapshot_fields`
Contract: POST /v1/page-templates/{pageId}/copy, 200
Status: met

**DF-R27** WHEN the operator docs are built THE SYSTEM SHALL say in `docs/src/content/docs/security/secrets-proxy.md` to set `VAMD_SECRETS_MASTER_KEY` from the secret manager in production, that the fallback key file sits beside the state database (`secrets.rs:1474-1522`, replacing the stale `:1150-1182`), and that app data is not encrypted by it.
Proves: docs/src/content/docs/security/secrets-proxy.md (vault section), docs build and review
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `app-data-survives-a-stop-while-the-rest-of-the-turn-rolls-back`
- `an-app-call-reply-says-durable-after-the-checkpoint`
- `a-data-folder-over-its-limit-is-not-durable`
- `a-data-folder-outside-the-app-folder-is-not-kept`
- `a-data-folder-named-mid-session-is-not-kept`
- `a-vamd-restart-keeps-app-data-from-its-last-checkpoint`
- `a-template-copy-starts-with-an-empty-data-folder`
- `a-bad-later-snapshot-keeps-the-last-good-one`

VAM `e2e/scenarios/` (firecracker):
- `app-data-survives-a-guest-crash-from-its-last-checkpoint`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | DF-R9, DF-R29 | A | coordinator, under Roshan's standing approval (2026-12-08 10:41Z) | W1 | The checkpoint gains `turn_round` (the newest turn commit round of the run when it was taken), so "the newer of" checkpoint and base (DF-R15) can be ordered: turn commits are stamped in seconds and cannot be ordered against `taken_at_ms`. Host-only file, no behaviour change. |
| 2026-12-08 | DF-R20 | A | coordinator, under Roshan's standing approval (2026-12-08 10:41Z) | W1 | Citation only: `compose_with_host_dir` is at `manifest.rs:237`, not `workspace.rs:1504` (tracker open question 10). |
| 2026-12-09 | DF-R15, DF-R16 | B | Roshan, 2026-12-09 03:45Z ("I'm okay for Lane 5 app crash", option B), relayed by the coordinator | W6 | A dead app session (no run; guest crash or vamd restart) is settled like DF-R16: live tree committed, each data folder replaced by its newest checkpoint. DF-R16 now names this case. Built as its own commit: `handle_terminate_session` marks an app session (no run) whose VMM was already gone, or whose guest did not answer the shutdown, and `settle_and_report` then plans its end with `plan_dead_app_session` (the DF-R16 compose, the checkpoint gate sealed first). A dead app session with no checkpoint commits the live tree unchanged, as DF-R16 says for a restart, not the base's copy of the folder. |
| 2026-12-09 | DF-R12 | A | Roshan, 2026-12-09 04:36Z ("yes", relayed by the coordinator) | W6 | An app session has no run, so a failed checkpoint there cannot write `app_data_checkpoint_failed` on "the run" as for a run's session. W6 writes it on the run that published the page version the call ran against (`page_versions.run_id`), so `a-data-folder-over-its-limit-is-not-durable` can read it from that run's events. A call in a live run writes it on that run as before. Drop this row and the call-path writer (`app_call::write_failed_event_without_a_run`) if the owner wants no event for an app session; the scenario's `then` step would go with it. |
| 2026-12-09 | DF-R1 | A (wording) | Roshan, 2026-12-09 04:36Z ("yes", relayed by the coordinator) | W6 | "No link" moves out of DF-R1: `page_publish` checks the `dataFolder` string and cannot see links in the tree. DF-R4 already refuses a linked data folder at session start (`app_data_dir_refused`, reason `link`), so nothing is kept through a link. No behaviour change. |
| 2026-12-29 | DF-R7, DF-R30 | B | coordinator 2026-12-29 11:36Z | #619, #623 | Nothing is saved after a request marked `only_look`, a check or a look (FA-R41). From FA2, `full-apps/2-publish-and-press.md`. |
