---
feature: data-sets
code: DS (DS1 uses DS-R1 to DS-R99)
lane: feat/data-sets
phase: DS1
title: The history file
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: the coordinator on 2026-12-24 19:49Z, with the recommended answers, under Roshan's delegation of 2026-12-24 19:31Z
approved_at: 2026-12-24T19:49:00Z
design: https://claude.ai/artifact/GaqZKrjPmamacFXwAtWtUy (sections 2, 3, 4 node setting, 5, 6, 8 phase DS1); repo copy design/data-sets.md
owner_page: https://claude.ai/artifact/QMTaYC4vY6RRqZGRTgGPVP
tracker: .cursor/workstreams/data-sets.md
repos:
  - VAM           # crates/vam-storage only
new_routes: []
changed_routes: []
depends_on_specs:
  - app-data-2-data-folder.md (5c): `DataLimits`, the frozen image, what a data folder can hold.
locked_decisions_relied_on:
  - Only a frozen image is trusted; "a copy of a filesystem nobody froze is not a commit" (`crates/vam-runtime/src/freeze.rs`).
  - VAM never opens the app's own database; it cuts files into 4 KB blocks and compares them (design section 3).
  - One history file per app on VAM's own disk, itself a SQLite file, not encrypted (design sections 3 and 5).
  - Kept versions are all for 24 hours, the last of each hour for 7 days, the last of each day for 30 days, and always the newest (design section 3).
  - Library code uses typed errors and never `unwrap` or `expect` (AGENTS.md section 4).
---

# DS1: The history file

Line numbers are VAM `51058d0`. Files and planned tests are in crate `vam-storage` (`src/`) unless said otherwise.

## Intent

One file per data set holds every kept version of an app's data. This phase builds the library that
saves a version, rebuilds any kept version exactly and thins old ones, and proves with a kill test that
a version reported as saved is not lost. Nothing calls it yet, so nothing visible changes.

## Out of scope

- The `data_sets` table, any caller in vamd, routes, events, notices and the app: DS2 to DS5.
- The node setting `VAMD_APP_DATA_HISTORY_MAX_BYTES` and the daily job: here the size cap is a parameter.
- The name of the button: DS3 finds it through the press id.
- Going back. The format already lets a later version point at old blocks (DS-R19), so DS3 needs no format change.
- Deleting a history, repairing a damaged one, encryption, copies outside the machine.
- Finding equal blocks in other places. A renamed file is stored again in full.
- End-to-end scenarios: with no caller in vamd none is possible. DS2 brings them, with the kill test on real microVMs.

## The file

New module `history_file.rs`; `Drive9Layout` gains `data_sets_dir()` and `data_set_path(id)`, the folder
`data-sets/` beside `kept/` (`config.rs:78-82`), which no garbage collection walks. Format 1 has the
design's four tables, `version`, `block`, `place` and `file`, plus three things the design does not list:

| Addition | Why |
|---|---|
| A mark in the SQLite header that says "VAM history file" and the format number | DS-R6 |
| A row in `file` that says "gone from this version on" | Without it a deleted file comes back on rebuild |
| One checksum per version, over its whole record (number, time, cause, who, press, app version) and its paths, rights, sizes and block checksums | A block checksum alone can't see a damaged row, and a damaged time would make thinning remove the wrong versions |

**Settings the build must use, tested against real SQLite on 2026-12-24:**

| Setting | Why |
|---|---|
| `journal_mode=DELETE`, not WAL | In WAL mode removed data stayed in the `-wal` file after thinning |
| `synchronous=EXTRA` (the prototype used `FULL`) | With `FULL`, SQLite doesn't force the folder after it removes the journal, so a power cut could undo a saved version |
| `secure_delete=ON`, `auto_vacuum=FULL`, `temp_store=MEMORY` | Removed data and free space go in the same commit; no app data in temp files |

`secure_delete=ON` alone is not enough (found while building, 2026-12-24): when SQLite moves rows between pages it
can leave stale copies in the unused part of a page. So a page has 512 bytes, a `block` row starts with zeros
(`lead`) and ends with padding (`pad`) so that the app's bytes are always on pages of their own, which SQLite
wipes; and a thinning clears the tables `version`, `place` and `file` and writes the kept rows anew.

Never open the history file other than through SQLite while a connection to it is open: closing any other
handle drops SQLite's locks. A folder may be opened and synced at any time. Read input piece by piece; do not copy `read_to_end` (`manifest.rs:416`).

## Requirements

### Make and open

**DS-R1** WHEN a history is created for a data set id THE SYSTEM SHALL make `data-sets/<id>.db` with the given files as version 1, or answer `AlreadyExists` and change nothing when that file is there, also when two callers create it at the same time.
Proves: history_file::tests::create_makes_the_file_with_version_1; history_file::tests::two_creators_one_wins_and_the_other_is_told
Status: met

**DS-R2** WHEN creating a history fails or is killed THE SYSTEM SHALL leave no file at `data-sets/<id>.db`, and the next create for that id SHALL remove what a dead create left beside it, never the work of one that is still running.
Two exceptions, in which a complete and sound version 1 that was never reported may stay: a kill in the moment after the finished file got its name, and a disk that fails the last sync and then also the removal.
Proves: history_file::tests::a_failed_create_leaves_no_history; history_file::tests::the_next_create_clears_an_unfinished_one; history_file::tests::clearing_never_touches_a_running_create; a_killed_create_leaves_no_history (tests/history_file_kill.rs)
Status: met

**DS-R3** WHEN an id is not 1 to 64 ASCII letters, digits, `-` or `_` THE SYSTEM SHALL answer `BadId` without touching the disk.
Proves: history_file::tests::an_id_can_never_leave_the_folder
Status: met

**DS-R4** WHEN the store makes `data-sets/`, a history file or its journal THE SYSTEM SHALL give the folder mode 0700 and the files mode 0600, whatever the umask.
Proves: history_file::tests::folder_file_and_journal_are_host_only
Status: met

**DS-R5** WHEN a history that has no file is opened THE SYSTEM SHALL answer `NotFound` and create nothing.
Proves: history_file::tests::opening_a_missing_history_is_an_error_and_makes_no_file
Status: met

**DS-R6** WHEN the opened file has a higher format number THE SYSTEM SHALL answer `NewerFormat`, and when it is empty, not a VAM history, holds no version or is shorter than the page count in its header it SHALL answer `Damaged`, in every case changing nothing beyond SQLite's own recovery of a killed write.
Proves: history_file::tests::a_newer_format_is_refused_untouched; history_file::tests::an_empty_cut_or_foreign_file_is_damaged_never_an_empty_history
Status: met

### Read the input

**DS-R7** WHEN files are read from a frozen image (`Drive9ImageIo::walk_image`) or from a folder THE SYSTEM SHALL store the same version from both for the same names, bytes and rights, with paths relative to the data folder and rights stored as 755 when any execute bit is set, else 644, as the image reader gives them today (`image_read.rs:245`).
Proves: history_file::tests::an_image_and_a_folder_with_the_same_files_give_the_same_version; history_file::tests::rights_become_755_or_644_from_both (also from 0600, 0400 and setuid)
Status: met

**DS-R8** WHEN the data folder holds links, devices, pipes, sockets, empty folders or names that `valid_component` refuses (`image_read.rs:241`) THE SYSTEM SHALL leave them out as today, never follow a link, and return how many links, special files and refused names it left out.
Proves: history_file::tests::links_and_special_files_are_left_out_and_counted; history_file::tests::empty_folders_are_left_out; history_file::tests::odd_names_are_left_out_the_same_from_image_and_folder
Status: met

**DS-R9** WHEN the data folder itself is missing, or it or a folder above it inside the workspace is a link or not a folder, THE SYSTEM SHALL answer `InputMissing` and add no version, while an existing folder with no files is a valid version.
Proves: history_file::tests::a_missing_data_folder_never_becomes_an_empty_version; history_file::tests::an_existing_empty_folder_is_a_version_with_no_files
Status: met

**DS-R10** WHEN the input passes the caller's `DataLimits` (today 256 MiB and 10,000 entries, where everything inside the data folder counts, also what DS-R8 leaves out) THE SYSTEM SHALL answer `OverBytes` or `OverEntries` before it reads the file that would pass them, and add no version.
Proves: history_file::tests::input_exactly_at_the_limits_is_saved; history_file::tests::input_over_a_limit_is_refused_before_the_read
Status: met

### Save

**DS-R11** WHEN files are saved THE SYSTEM SHALL cut each into 4 KiB blocks, the last one shorter, whatever piece sizes the reader hands out, and store only the blocks that differ from the newest version at the same path and position.
Proves: history_file::tests::only_changed_blocks_are_stored; history_file::tests::the_size_of_the_pieces_read_does_not_matter
Status: met

**DS-R12** WHEN a version is added THE SYSTEM SHALL give it the newest number plus one, never a number used before, also after thinning, and record the caller's time (UTC, milliseconds), cause (press, failed press, agent edit, went back, moved in, new app or tables changed), who, press id if any and app version if any, and the total size of its files.
Proves: history_file::tests::a_version_keeps_its_whole_record; history_file::tests::numbers_only_go_up_also_after_thinning
Status: met

**DS-R13** WHEN names, bytes and rights all equal the newest version THE SYSTEM SHALL add no version and answer `Unchanged` with the newest number, after forcing the folder `data-sets/` to disk (the file's bytes are already there).
Proves: history_file::tests::an_unchanged_save_adds_no_version_but_still_syncs; history_file::tests::a_change_of_rights_alone_is_a_new_version_with_no_blocks
Status: met

**DS-R14** WHEN create, save or thin answers success THE SYSTEM SHALL first have forced the file, the removal of its journal and, for a new file, its entry in `data-sets/` and that folder's own entry to disk.
Proves: history_file::tests::every_connection_uses_the_safe_settings; history_file::tests::create_syncs_the_file_and_both_folders_before_it_answers
Status: met

**DS-R15** WHEN a save fails (disk full, input unreadable or changing size, over a limit) THE SYSTEM SHALL answer a typed error, `DiskFull` for a full disk, and leave the versions, the file size and the folder as they were before the save.
Proves: history_file::tests::a_full_disk_keeps_the_last_good_version; history_file::tests::a_read_error_halfway_leaves_nothing_behind
Status: met

**DS-R28** WHEN a save finds that any row or block of the newest version is missing or wrong THE SYSTEM SHALL answer `Damaged` and add no version, never `Unchanged`.
Proves: history_file::tests::a_save_over_a_damaged_newest_version_is_refused
Status: met

### Rebuild and list

**DS-R16** WHEN a kept version is rebuilt THE SYSTEM SHALL give exactly the names, bytes, sizes and rights that were saved, also for files that were deleted and made again, shrunk and grown again, renamed, empty, or not a multiple of 4 KiB long.
Proves: history_file::tests::every_version_of_a_random_history_rebuilds_exactly; history_file::tests::a_very_deep_and_long_path_comes_back; history_file::tests::deleted_then_made_again_shows_no_old_bytes; history_file::tests::shrunk_then_grown_shows_no_old_bytes
Status: met

**DS-R17** WHEN a version is rebuilt THE SYSTEM SHALL write it to a target folder that must not exist yet, which appears under its own name only when the version is complete and checked and never replaces a folder made meanwhile, and remove its unfinished work on any error, with `DiskFull` for a full disk.
Proves: history_file::tests::the_target_appears_only_when_complete; history_file::tests::an_existing_target_is_refused_untouched (also one made during the rebuild); history_file::tests::a_full_disk_during_a_rebuild_leaves_no_target
Status: met

**DS-R18** WHEN a rebuild meets a block, a row, a stored path or a version checksum that is missing or wrong THE SYSTEM SHALL answer `Damaged` with the version number and make no target folder.
Proves: history_file::tests::one_flipped_byte_in_a_block_is_damaged; history_file::tests::a_missing_or_wrong_row_is_damaged; history_file::tests::a_stored_path_that_leaves_the_folder_is_damaged
Status: met

**DS-R19** WHEN a later version points at a block that an earlier version stored THE SYSTEM SHALL rebuild both exactly and keep that block while any kept version uses it.
Proves: history_file::tests::a_version_can_reuse_old_blocks_and_outlive_their_first_version (the test writes the rows itself)
Status: met

**DS-R20** WHEN versions are listed THE SYSTEM SHALL return every kept version's record, highest number first, without reading any block's bytes, and answer `VersionGone` when a number that is not kept is rebuilt.
Proves: history_file::tests::listing_works_when_every_block_is_damaged; history_file::tests::a_version_that_is_not_kept_is_gone
Status: met

### Thin

**DS-R21** WHEN a history is thinned at a given time THE SYSTEM SHALL keep exactly the versions chosen by a pure function of the version list and that time, by the table below.
Proves: history_file::tests::thinning_keeps_by_the_table_at_every_boundary; history_file::tests::thinning_daily_or_once_ends_the_same; history_file::tests::a_clock_that_went_back_removes_nothing_too_early
Status: met

| Age at that time | Kept |
|---|---|
| Up to and including 24 hours, or a time in the future | Every version |
| Up to and including 7 days | The last version of its hour |
| Up to and including 30 days | The last version of its day |
| Older | None, except the newest version, which always stays |

Hours and days are clock hours and days in UTC. "Last" and "newest" mean the highest number, never the latest time,
and "its hour" and "its day" count every version of that hour or day, also those in a younger row of the table.

**DS-R22** WHEN the file is still over the caller's size cap after DS-R21 THE SYSTEM SHALL remove the oldest versions one by one until it fits or only the newest two are left, also when they are younger than 24 hours and when those two are over the cap.
Proves: history_file::tests::over_the_cap_the_oldest_go_first; history_file::tests::the_newest_stays_even_when_it_alone_is_over_the_cap; history_file::tests::the_size_before_a_commit_is_the_size_after_it
Status: pending (met for one kept version; two from the DS4 build, `history_file::tests::the_size_cap_keeps_the_newest_two`)

**DS-R23** WHEN a history is thinned THE SYSTEM SHALL do all of it or, on an error or a kill, none of it, and leave every kept version with its number and its exact content.
Proves: history_file::tests::kept_versions_stay_exact_after_thinning; history_file::tests::a_failed_thinning_changes_nothing
Status: met

**DS-R24** WHEN thinning answers success THE SYSTEM SHALL have removed the bytes and file names that only removed versions used, including blocks of files that were later deleted or shrunk, from the history file and its journal in the same commit, and leave no free pages in the file.
Proves: history_file::tests::removed_bytes_and_names_are_in_no_file_of_the_folder; history_file::tests::blocks_of_a_deleted_or_shrunk_file_go_too; history_file::tests::the_file_gets_smaller; history_file::tests::a_block_row_keeps_no_app_bytes_beside_other_rows
Status: met

**DS-R29** WHEN a thinning finds a damaged version record, or a missing or wrong row or block of the newest version, THE SYSTEM SHALL answer `Damaged` and remove nothing.
Proves: history_file::tests::thinning_a_damaged_history_removes_nothing (a wrong time; a flipped byte in the newest version)
Status: met

### Together, and killed

**DS-R25** WHEN several callers, in one process or several, use one history at the same time THE SYSTEM SHALL let writers go one after the other, each new version with its own number, give every reader one whole version, and answer `Busy` when the wait passes the time the caller gave.
Proves: history_file::tests::two_writers_never_share_a_number; history_file::tests::reading_an_old_version_while_saving_and_thinning_is_exact; history_file::tests::a_wait_that_is_too_long_is_busy; two_processes_never_share_a_number (tests/history_file_kill.rs)
Status: met

**DS-R26** WHEN a process that saves or thins is killed with SIGKILL at a random moment THE SYSTEM SHALL, on the next open, have every version it had reported as saved, exact, and have a killed thinning either whole or not at all.
Proves: a_killed_save_keeps_every_reported_version; a_killed_thinning_is_whole_or_not_at_all (tests/history_file_kill.rs)
Status: met

**DS-R27** WHEN the store returns an error or writes a log line THE SYSTEM SHALL name only the data set id, version number, step, limit and system error code, never a byte, file name or path from the app's data.
Proves: history_file::tests::errors_and_logs_never_show_app_data_or_names (today's readers do name paths: `manifest.rs:783`, `error.rs:85`)
Status: met

## Tests to add

- Unit tests in `history_file.rs`, as named above. A full disk is made with SQLite's own page limit; a read
  error and the order of disk syncs with a test reader and a test hook.
- `crates/vam-storage/tests/history_file_kill.rs`: a real child process runs the real store, prints a
  version's number and checksum only after the save answered, and is killed after a random wait. 100 kills
  while saving, 100 while thinning and 20 while creating. After each, SQLite's integrity check passes, every reported version
  that should be kept rebuilds exactly, and the next save works. The test fails if no kill in a group
  landed inside a write, seen by the journal left behind, and prints its random seed.
- **What the kill test does not prove:** a power cut. After a kill the operating system still writes what it
  holds. DS-R14's settings are for that case, and here only the settings and the sync calls are checked.

## Hand-off

- **DS2:** makes the data folder for a new app before the first save (DS-R9) and brings the scenarios and the kill test on microVMs.
- **DS4:** must guard its daily thinning against a node clock that jumps far ahead. DS-R21 trusts the time it is given, so a wrong one would remove every version but the newest.

## Answers taken with the approval

A sixth cause, "new app"; a missing data folder refuses the save; the size cap may remove versions younger than 24 hours; rights are kept as 755 or 644; links and empty folders stay out.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | DS-R24 | A | the coordinator, 2026-12-24 20:22Z | #524 | No change to the requirement. How it is met: 512-byte pages, the columns `lead` and `pad` in `block`, and small rows written anew by a thinning, because `secure_delete=ON` leaves stale copies of moved rows. Two proofs added (DS-R22, DS-R24). |
| 2026-12-24 | DS-R2 | B | the coordinator, 2026-12-24 20:22Z, under Roshan's delegation of 19:31Z | #524 | "Leave no file" gets two exceptions that no code can rule out. A kill just after the finished file got its name leaves a complete, sound version 1 that was never reported, as DS-R26 allows for a save. A disk that fails the last sync and then also the removal can leave that same file. In both cases the next create answers `AlreadyExists`. |
| 2026-12-24 | DS-R22 | B | chosen by the coordinator, 2026-12-24 20:36Z, under Roshan's delegation of 19:31Z | the DS4 build | The size cap keeps the newest two versions, before only the newest, so one huge bad save can't remove the last good one. The code of #524 still keeps one; the change and its test are in the DS4 build. |
| 2026-12-25 | DS-R16 | A | approved with DS2's spec (2-data-moves-in.md, "Added to DS1's library") | the DS2 build | Added: one file of a version can be read by itself, with a size limit and its sums checked, and a version's file list with sizes and rights (`read_file`, `files`). |
| 2026-12-25 | DS-R12 | A | approved with DS2's spec (2-data-moves-in.md, "Added to DS1's library") | the DS2 build | Added: a save may name the version it builds on, and answers `Moved` when that isn't the newest (`SaveRules.base`). |
| 2026-12-25 | DS-R15 | A | approved with DS2's spec (2-data-moves-in.md, "Added to DS1's library") | the DS2 build | Added: a save asks its caller one last time before the version becomes final, and answers `GivenUp` on a no (`SaveRules.last_question`). |
| 2026-12-25 | DS-R5 | A | approved with DS2's spec (2-data-moves-in.md, "Added to DS1's library") | the DS2 build | Added: a history can be set aside under another name, and whether one exists can be asked without opening it (`set_aside`, `exists`, `any`). |
| 2026-12-25 | DS-R9 | A | approved with DS2's spec (2-data-moves-in.md, "Added to DS1's library") | the DS2 build | Added: a history can be made with no files and no folder to read (`DataInput::Empty`). New error kind `InputReplaced`: a link or a file stands where the folder should be. |
| 2026-12-29 | DS-R12 | B | coordinator 2026-12-29 11:52Z | | A seventh stored cause, `tables_changed` (FA-R76). From FA3, `full-apps/3-tables-that-change.md`. |
