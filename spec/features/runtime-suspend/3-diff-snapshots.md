---
feature: Suspend and resume
code: SU
lane: runtime-suspend (branch feat/runtime-suspend)
phase: SU3
status: shipped
shipped: 2026-12-11 (lane release feat/runtime-suspend to main)
verified: 2026-12-11, PR #448 (2a873d6c) and PR #449 (25ba98eb) merged into the lane; every requirement met; microVM resume scenarios green on the diff path
approved_by: coordinator under Roshan's standing harness-drive permission, 2026-12-11 05:00Z
design: design/runtime-suspend.md (§8 SU3 "Smaller, faster snapshots"; §3, §5, §6 as for SU1)
tracker: .cursor/workstreams/runtime-suspend.md
new_routes: []
locked_decisions_relied_on:
  - H3 (approved 2026-12-09): snapshots encrypted; today's path is the fall-back
  - SU1 and SU2 (specs 1-suspend-parked-runs.md, 2-suspend-between-runs.md): snapshot store, sealing (SU-R3, R16), resume path, fall-backs, receipt lines, drops
  - Golden snapshots are shared, hold no user data, and are kept per key until re-baked (golden.rs)
depends_on: SU1 verified, SU2 built
---

# SU3: Smaller snapshots (diff against the golden base)

## Intent

Most of a parked VM's memory is still the golden snapshot it was restored from. Save only the pages
the session changed (a Firecracker diff snapshot against the golden memory), seal only the parts of
a file that hold data, and at resume rebuild the memory from the golden file plus the diff. Park and
resume then write, encrypt and read a fraction of the bytes. Every failure still falls back.

## Out of scope

- Decrypting memory on page fault (a userfaultfd page server). Firecracker already maps the memory
  file lazily (`File` backend, MAP_PRIVATE); only the up-front decryption remains, and with a diff
  it is small. Later, tracked.
- Diffs of a VM that did not boot from a golden snapshot (cold boot, or resumed from a suspended
  snapshot): they keep writing full snapshots.
- Chains of diffs, `snapshot-editor`, warm pool (SU4).
- Any route, tool or guest message.

## Requirements

**SU-R26.** WHEN `VAMD_SUSPEND=1` on a microVM node and a session is restored from a golden snapshot, THE SYSTEM SHALL load it with Firecracker's `track_dirty_pages` on; WHEN the switch is off, the load SHALL be exactly today's (no tracking, no cost).
Scenario: hermetic test `golden_restore_tracks_dirty_pages_only_with_suspend_on` (new; the mock VMM records the load parameters)
Status: met

**SU-R27.** WHEN a park (SU-R2) or a clean run end (SU-R18) snapshots a session that was restored from a golden snapshot with tracking on, THE SYSTEM SHALL write a `Diff` snapshot (the pages dirtied since the load; the state file in full) and record on the row that it is a diff of that golden key; any other session SHALL write a `Full` snapshot as today. The row's `bytes` (and so the node cap, SU-R5) count the sealed files as stored.
Scenario: hermetic test `a_golden_session_parks_as_a_diff` (new; includes a cold-booted session that parks full)
Status: met

**SU-R28.** WHEN a snapshot file is sealed (SU-R3, R16), THE SYSTEM SHALL encrypt only its data regions (found with `SEEK_DATA`/`SEEK_HOLE`), bind each chunk's file offset into its authenticated data, record the file's length, and on decrypt write each chunk at its offset so holes stay holes; a moved, dropped or reordered chunk SHALL fail to decrypt. The sealed format version is bumped (no file of the old version exists outside test nodes: the switch is off by default and the lane is unreleased; an old file fails to decrypt and falls back).
Scenario: unit tests `sealing_keeps_holes` and `a_moved_chunk_fails_to_decrypt` (new)
Status: met

**SU-R29.** WHEN a diff snapshot is resumed (SU-R6, R21), THE SYSTEM SHALL check that the golden snapshot of its recorded key is still on the node, build the memory file in the resume folder as a copy of the golden memory (a reflink where the filesystem allows, else a sparse copy) with the decrypted diff regions written at their offsets, and load it as SU-R6 does; a missing golden base SHALL fall back (SU-R8) with `suspend fell back: the golden base is gone`. The built file is removed after the load, as today.
Scenario: `a-parked-run-resumes-on-its-own-machine` and `a-follow-up-runs-on-the-machine-the-last-run-left` (existing; they now take the diff path on CI's jailed microVM node); hermetic test `diff_resume_falls_back_when_the_golden_base_is_gone` (new)
Status: met

**SU-R30.** WHEN the change ships, THE SYSTEM SHALL say in `runtime/workflow.md` that a suspended VM restored from a golden snapshot is saved as a diff against it, that dirty-page tracking runs only while `VAMD_SUSPEND` is on, and that a re-bake of the golden snapshot makes older diffs fall back.
Unproven: docs; `cargo run -p vam-e2e -- check` passes.
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-11 | SU-R29 | A | coordinator (wave plan) | SU3 PR A | until PR B, a diff row falls back at resume (`suspend fell back: diff resume is not built yet`) |
| 2026-12-11 | SU-R29 | A | coordinator | SU3 PR B | the PR A guard is removed; diff rows resume. A diff row records the golden memory file it was taken against (`diff_base` is `<key>@<size>-<mtime>`): the key is a hash of the inputs, so a re-bake of an evicted snapshot has the same key and a different memory file, and such a diff falls back |
| 2026-12-11 | SU-R28 | A | coordinator | review fixes for #455 | A diff memory file is sealed only when the filesystem reports its holes; with no hole detection, or a file that reports none, the diff is refused (the run parks or ends the old way), so a clean page is never sealed as data and written over the golden copy |
| 2026-12-11 | SU-R29 | A | coordinator | review fixes for #455 (second review) | The memory identity in `diff_base` also names the file's device and inode (`<key>@<size>-<mtime>.<nsec>-<dev>.<ino>`), so a file replaced by another of the same size and modification time is told apart; a row recorded in the older form never matches and falls back |
