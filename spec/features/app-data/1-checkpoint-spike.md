---
feature: app-data
code: AD
lane: feat/app-data
phase: 5b
title: Data checkpoint spike
status: verified
verified_at: 2026-12-08T10:45Z
approved_by: coordinator for Roshan (standing approval 2026-12-08 07:23Z)
approved_at: 2026-12-08T07:48Z
design: design/pages-app-data.md on feat/app-data (sections 2, 3, 4.1 to 4.3, 5, 6, 8 phase 5b and spike pass criteria); https://claude.ai/artifact/TFPTxXfP69ZgMpBLJkVqxn
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # spike code and results; nothing merged to main
new_routes: []
changed_routes: []
pending_owner_choices:
  - Exempt one declared data folder from rollback (design question 1). Not decided here; the spike only informs it.
  - Checkpoint by an `app_data` flag on `CommitTurnRequest` (question 5). The spike may prototype it; it ships only in 5c.
locked_decisions_relied_on:
  - Only a frozen image is trusted; "a copy of a filesystem nobody froze is not a commit" (`crates/vam-runtime/src/freeze.rs`, design section 2).
  - A stop, a guest crash and a vamd restart with a running run end as `Disposition::Stopped`; HEAD becomes the last turn commit plus host `.vam/` (`turn_commit.rs`, `session_end.rs`).
  - The session image is ext4 without a journal (`crates/vam-storage/src/disk.rs:250-255`).
  - The exempt set is read from HEAD's manifests at session start; a guest cannot widen it (design section 5).
---

# 5b: Data checkpoint spike

Notes: line numbers are VAM `193165b`. The spike runs on the KVM CI job and a dev KVM host. It
prototypes the design's checkpoint and compose (`checkpoint_data`, `compose_with_subtrees`) only
far enough to measure them.

## Intent

Find out, by killing VMs and timing reads, whether a frozen copy of one data folder can be kept
safely and quickly enough when the rest of the workspace rolls back. The result is a go or no-go
for 5c.

## Out of scope

- Shipping anything: the `app_data` flag, `durable`, `app-data.json`, events, limits, manifest
  `data.dir`, snapshot fields and template copy all belong to 5c.
- The rollback exemption decision itself (owner, design question 1).
- The URL secret leak fix (5a). Lane 4's AppCall; the spike calls the checkpoint itself.
- Host (vamd) crash during a checkpoint; external databases.

## Requirements

**AD-R1** WHEN a SQLite write loop runs in the data folder, in rollback journal mode and in WAL
mode, and the spike kills the VM at a random moment 200 times per mode THE SYSTEM SHALL compose a
HEAD (last turn commit plus newest checkpoint of the data folder) that passes
`PRAGMA integrity_check` every time.
Proves: Proven: run 48030692492, 400 of 400 composed HEADs pass integrity_check (journal 200, wal 200); VAM PR 343 results
Status: met

**AD-R2** WHEN a checkpoint was acknowledged to the guest before a kill THE SYSTEM SHALL hold every
write made before that checkpoint in the composed HEAD, in all 400 runs of AD-R1.
Proves: Proven: run 48030692492, every acked row present in all 400 runs; VAM PR 343 results
Status: met

**AD-R3** WHEN the data folder holds 10 MB THE SYSTEM SHALL finish freeze plus subtree read in
under 150 ms.
Proves: Proven: run 48035315714, release build, slowest 76.3 / 84.6 ms of 2 x 20 (debug build in run 48030692492: slowest 218 ms, see spec changes); VAM PR 343 results
PR body; pass judged on the slowest run, a spike choice stricter than the design's "under 150 ms")
Status: met

**AD-R4** WHEN the data folder is at the 256 MiB cap THE SYSTEM SHALL finish freeze plus subtree
read in under 5 s. The 10,000-entry cap and the 5 s frozen-time limit as enforced limits are left to 5c.
Proves: Proven: run 48035315714, release build, slowest 543 / 550 ms (debug: 4.37 s); VAM PR 343 results
Status: met

**AD-R5** WHEN AD-R3 or AD-R4 fails THE SYSTEM SHALL measure the design's fallback, a reflink copy
of the image per call read lazily at session end, with the same sizes and kill test.
Proves: Not triggered on the release build; measured anyway in run 48035315714: 256 MiB slowest 158 ms, 20 + 20 kills pass; VAM PR 343 results
Status: met

**AD-R6** WHEN the VM is killed THE SYSTEM SHALL also read the data folder from the live, unfrozen
image and record how often it fails `integrity_check` or misses acknowledged writes, to show why
it is not used.
Proves: Recorded: 0 live-image failures in 400 kills (run 48030692492), 0 in 40 fallback and 20 directory kills; why in VAM PR 343 results
Status: met

**AD-R7** WHEN a guest edits an app manifest during a session to name another folder THE SYSTEM
SHALL keep, after a kill, only the folders read from HEAD at session start, and roll the newly
named folder back.
Proves: Proven: run 48030692492, journal and wal, only data/notes kept; directory backend too (run 48035315714)
Status: met

**AD-R8** WHEN the same write loop and kills run on the directory (process) backend, where the host
copies the folder from the session tree THE SYSTEM SHALL give the same results as AD-R1, AD-R2 and AD-R7.
Proves: Proven: run 48035315714, directory backend 10 + 10 kills pass (count per the approved wave plan), AD-R7 passes both modes
Status: met

**AD-R9** WHEN the spike ends THE SYSTEM SHALL state in the PR body pass or fail for each of the
design's five criteria (1 kill test: AD-R1, AD-R2; 2 timing: AD-R3, AD-R4; 3 live-image read: AD-R6; 4 manifest edit: AD-R7; 5 directory backend: AD-R8) and a go or no-go for 5c, with the reason for any no-go.
Proves: Proven: VAM PR 343 results (five-criteria table, GO for 5c)
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | AD-R3, AD-R4 | A (method) | coordinator, under Roshan's standing approval (2026-12-08 10:30Z) | 343 | Timing judged on a release build of the host, as vamd ships; the debug build missed AD-R3 (slowest 218 ms). Requirement text unchanged. |
