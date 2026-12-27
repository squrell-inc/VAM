---
feature: Suspend and resume
code: SU
lane: runtime-suspend (branch feat/runtime-suspend)
phase: SU1
status: shipped
shipped: 2026-12-11 (lane release feat/runtime-suspend to main)
verified: 2026-12-11, PRs #423 #425 #434 merged into feat/runtime-suspend; every requirement met; microVM scenarios green on CI (firecracker job, head a4cd7937)
approved_by: coordinator for Roshan (owner), 2026-12-10 15:52Z, under Roshan's 2026-12-09 delegation for the harness lanes (answers: settle at last turn commit, gate keepWarm in scenarios)
design: design/runtime-suspend.md (§2 flows, §3 Data, §4 Interfaces, §5 safety, §6 failure paths, §8 SU1, §9 answers 1-5)
tracker: .cursor/workstreams/agent-runtime.md (A11, Phase 5 park)
new_routes: []
locked_decisions_relied_on:
  - H3 (approved 2026-12-09): session suspend replaces "one run, one VM" with today's path as fall-back; snapshots encrypted; erase and forget drop snapshots; expiry no longer than the erase promise
  - Keep-warm park of a run waiting on a person (docs/src/content/docs/runtime/workflow.md, sweep_keep_warm in manager.rs); the parked run keeps its workspace reserved
  - Resume from the host's own checkpoint (HITL checkpoint, crash resume); the guest is never the source of the conversation
  - Golden restore onto the session's own vsock socket (vsock_override) and a free allocator slot per session (RR1, design/runtime-restores.md)
  - The instance id, not the CID, binds a guest to its session; a restored guest is reseeded (driver::reseed_guest_after_snapshot), not re-handshaken
  - Nothing parks while a background process or worker runs (design/long-work.md §8)
depends_on: RR1 (feat/runtime-restores) merged to main; no SU1 wave that restores a run snapshot is built before that
---

# SU1: Suspend parked runs

## Intent

When a run parked on a person (approval or question) reaches the end of its keep-warm window, the
node saves its VM to disk, memory included, instead of throwing it away. When the decision arrives,
the run resumes on that saved machine, so its processes and loaded state survive. Every failure
falls back to today's fresh-VM resume. Off by default (`VAMD_SUSPEND=0`). Blocked on RR1 reaching
main (a resumed snapshot takes a free allocator slot, as RR1 makes golden restores do).

## Out of scope

- Suspend between runs of a thread (SU2); diff snapshots and lazy memory (SU3); warm pool (SU4); fork.
- Turning suspend on by default (waits for the memory erase hook M12).
- Any new API route, built-in tool, guest message or app change. A guest code change is allowed only
  if R7 needs it (then the deploy note says: rebuild the guest image).
- A new keep-warm setting: scenarios use the existing playbook gate field `keepWarm`.
- Process mode, App sessions, storage profiles other than `default`.
- Keeping snapshots across kernel, rootfs, Firecracker or size changes (they fall back).

## Allowed routes

None. Only changes: the `session.booted` event value `bootPath: suspended`, receipt lines, three operator settings.

## Requirements

**SU-R1.** WHEN `VAMD_SUSPEND` is unset or `0`, THE SYSTEM SHALL park and resume runs exactly as today and SHALL write no snapshot.
Scenario: hermetic test `suspend_off_parks_as_today` (new; microVM path with mock VMM: no `create_snapshot` call, no `suspend/` folder, no `run_suspend` row). Existing `approval-suspends-and-resumes` and `parked-approval-survives-a-restart` (process mode) still pass.
Status: met

**SU-R2.** WHEN `VAMD_SUSPEND=1` on a microVM node and a run's keep-warm window ends, THE SYSTEM SHALL, in this order: pause the VM; write a full snapshot (VM state and memory) with the existing `create_snapshot` call into `<drive9 root>/suspend/<run hash>/`; move the session's own disk image there unchanged as `disk.ext4`; kill the VMM without a guest Shutdown; settle the workspace at the last complete turn commit (the base a stop uses; a parked run writes nothing after its approval round); release the write lock and reserve the workspace as `sweep_keep_warm` does today. No host-to-guest freeze message is sent.
Scenario: `a-parked-run-resumes-on-its-own-machine` (new); hermetic test `keep_warm_end_writes_a_snapshot` (new)
Status: met

**SU-R3.** WHEN a snapshot is written, THE SYSTEM SHALL encrypt the memory file with AES-256-GCM in chunks under a per-snapshot key derived (HKDF-SHA256, salt = run hash plus a random per-file salt stored in the file header) from the node's secrets master key (`VAMD_SECRETS_MASTER_KEY` or its key file, `secrets.rs`), SHALL create the folder mode 0700 owned by vamd's uid (never a jail uid), and SHALL leave no plaintext memory file on disk once the write ends.
Unproven: hermetic test `snapshot_memory_is_encrypted_at_rest` (new; no plaintext file left, ciphertext does not contain a marker the mock guest memory held, wrong key fails to decrypt, folder mode is 0700 and owned by vamd's uid)
Status: met

**SU-R4.** WHEN a snapshot is being written or is kept, THE SYSTEM SHALL hold one `run_suspend` row for the run with `state` (`WRITING`, `SUSPENDED`, `RESUMING`), `golden_key`, `workspace_head`, `vm_size`, `dir`, `bytes`, `expires_at` and `created_at`, (a new table created by vamd's schema setup, `run_id` the primary key), and SHALL never hold more than one snapshot per run.
Unproven: hermetic test `keep_warm_end_writes_a_snapshot` (row fields asserted; a second write for the same run is refused and leaves one folder)
Status: met

**SU-R5.** WHEN the keep-warm window ends for a run that cannot be suspended (process mode, an App session, a storage profile other than `default`, a background process or worker running, by the same check that stops a wait from parking, or the node's snapshots would pass `VAMD_SUSPEND_MAX_BYTES`, default 20 GiB), THE SYSTEM SHALL park it the old way and log the reason at info level; the receipt of that run, once it resumes, SHALL say `suspend skipped: <reason>`.
Unproven: hermetic test `ineligible_runs_park_the_old_way` (new; one case per reason, receipt text asserted). Wave 2 built the eligibility check, the old-way park and the info log (app session, storage profile and node limit at sweep level; process mode and background work at `suspend::tests::each_ineligible_reason_is_named`, as neither can be built hermetically); wave 3 persists the reason in `run_suspend_note` and the receipt prints it (the test asserts the receipt text per case).
Status: met

**SU-R6.** WHEN the decision for a suspended run arrives and its snapshot is usable (the row is `SUSPENDED`; the node's golden key for the run's image and size equals `golden_key`; workspace HEAD equals `workspace_head`; `vm_state.bin.enc`, `vm_mem.bin.enc` and `disk.ext4.enc` exist under `dir`; all three decrypt (SU-R16); `expires_at` is in the future), THE SYSTEM SHALL mark the row `RESUMING`, decrypt the memory, state and disk files into the session's folder (SU-R16), take a free allocator slot, load the snapshot with the new session's vsock path and the kept disk image, resume the VM, and SHALL emit `session.booted` with `data.bootPath: suspended`. The kept disk, decrypted (SU-R16) and moved into the new session's image path, SHALL be attached as the data drive with its contents unchanged (no new session image is built for it).
Scenario: `a-parked-run-resumes-on-its-own-machine` (new); hermetic test `suspend_resume_loads_snapshot` (new; mock VMM sees `load_snapshot` with the new vsock path and the kept disk, the session holds a free slot, bootPath `suspended`)
Status: met

**SU-R7.** WHEN a guest resumes from a run snapshot, THE SYSTEM SHALL reseed the guest as for a golden restore before brokers start and before the session is Running, the guest SHALL drop any task whose transport died, and the host SHALL then send the same resume task it sends today, from its own checkpoint. If the guest needs a change for this, it is made in `vam-runtime` with a guest unit test, and the deploy note says to rebuild the guest image.
Scenario: `a-parked-run-resumes-on-its-own-machine` (new; a file the agent wrote to guest tmpfs before the park is still there after Approve, which a fresh VM cannot have)
Status: met

**SU-R8.** WHEN a suspended resume cannot go ahead (golden key changed, node master key changed so decryption fails, HEAD moved, a file missing, expired, the load fails, or the reseed does not complete within the boot timeout, in which case the VM is killed first), THE SYSTEM SHALL delete the snapshot and resume the run on a fresh VM as today, and the receipt SHALL say `suspend fell back: <reason>`.
Scenario: `a-parked-run-falls-back-when-its-snapshot-is-gone` (new; snapshot folder removed while parked, run still succeeds with bootPath `restore` or `cold`); hermetic test `resume_falls_back_on_each_reason` (new; receipt text asserted for each reason)
Status: met

**SU-R9.** WHEN a run resumed from its snapshot, THE SYSTEM SHALL delete the snapshot files and row, and the receipt SHALL carry the line `resumed from suspend` with the snapshot's age.
Scenario: `a-parked-run-resumes-on-its-own-machine` (new; receipt line asserted)
Status: met

**SU-R10.** WHEN a suspended run reaches any end state (including stop while suspended, and the end a resume refused for a revoked or deleted agent leads to), is deleted, or its Space is erased, THE SYSTEM SHALL delete its snapshot files and row.
Scenario: `stopping-a-suspended-run-drops-its-snapshot` (new); hermetic test `run_end_and_space_erase_drop_snapshots` (new)
Status: met

**SU-R11.** WHEN vamd records a memory `forget` answered for a person, THE SYSTEM SHALL delete the snapshots of every suspended run of that person. (Erase of a person's memory joins through the M12 erase hook when it lands; until then suspend stays off by default.)
Unproven: hermetic test `forget_drops_the_persons_snapshots` (new)
Status: met

**SU-R12.** WHEN a snapshot passes `expires_at` (park time plus `VAMD_SUSPEND_TTL_SECS`, default 86400, never later than the workspace reservation's expiry), THE SYSTEM SHALL delete it in a sweep, and the run SHALL later resume the old way.
Unproven: hermetic test `expired_snapshots_are_swept` (new; also asserts `expires_at` is clamped to the reservation's expiry when that is sooner)
Status: met

**SU-R13.** WHEN vamd starts, THE SYSTEM SHALL delete files of rows in `WRITING` or `RESUMING` and leave `SUSPENDED` rows in place; at start and in each expiry sweep it SHALL delete folders under `suspend/` with no row; at start it SHALL also delete any `suspend-resume` folder (decrypted files of a resume cut short) under `sessions/*` and `kept/*`; a run whose resume was cut short SHALL be taken by today's crash resume.
Unproven: hermetic test `startup_cleans_half_written_snapshots` (new)
Status: met

**SU-R14.** WHEN writing a snapshot fails (disk full, VMM error), THE SYSTEM SHALL delete the partial files and row and park the run the old way.
Unproven: hermetic test `failed_write_parks_the_old_way` (new; mock VMM fails `create_snapshot`)
Status: met

**SU-R15.** WHEN the change ships, THE SYSTEM SHALL have docs that say so: `docs/.../runtime/workflow.md` describes suspend at park with its settings and fall-back, `docs/.../architecture/cold-start.md` updates "Not built", `design/agent-runtime.md` notes A11 now has a suspend path (off by default), and the operator settings `VAMD_SUSPEND`, `VAMD_SUSPEND_TTL_SECS`, `VAMD_SUSPEND_MAX_BYTES` are listed where other `VAMD_` settings are.
Unproven: docs; `cargo run -p vam-e2e -- check` passes and the spec review greps the three setting names in the docs (they are in `docs/.../orchestrator/overview.md` and `docs/.../runtime/workflow.md`).
Status: met

**SU-R16.** WHEN a snapshot is written, THE SYSTEM SHALL encrypt `vm_state.bin` and `disk.ext4` the same way as the memory file (chunked AES-256-GCM under a key derived from the node's master key, the run hash and a random per-file salt), with the file's role (memory, state or disk) bound in every chunk's associated data so a file cannot be swapped between roles or between runs; no plaintext state, memory or disk file SHALL remain in the snapshot folder once the row is `SUSPENDED`; on resume each is decrypted into the new session's folder before the load, and any file that fails to decrypt falls back as SU-R8 (cannot decrypt).
Unproven: hermetic tests `snapshot_state_and_disk_are_encrypted_at_rest` (new; folder holds only sealed files, a marker in the state and disk is absent from the ciphertext, a sealed file renamed to another role or copied from another run fails to decrypt) and `swapped_snapshot_files_fall_back` (new; resume falls back with `suspend fell back: cannot decrypt`)
Status: met

## Scenarios

All new ones are `needs: firecracker`, mock replies, no model cost, in the advisory `firecracker` CI job, and run vamd with `VAMD_SUSPEND=1`. The agent's approval sits on a playbook gate with `keepWarm` of a few seconds (existing gate field), so the test waits past keep-warm cheaply.

- `a-parked-run-resumes-on-its-own-machine`: an agent with a shell and a guarded tool writes a marker to `/tmp`, then asks for approval; the test waits past keep-warm; Approve; the run's shell finds the marker; `session.booted` has `bootPath: suspended`; receipt has `resumed from suspend`.
- `a-parked-run-falls-back-when-its-snapshot-is-gone`: as above, the snapshot folder is removed while parked; Approve; the run succeeds, the marker is gone, receipt says `suspend fell back`.
- `stopping-a-suspended-run-drops-its-snapshot`: park past keep-warm, stop the run; the run ends as today's stop does (FAILED, "stopped by user"); no folder under `suspend/` remains.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | SU-R3 | A | coordinator (harness drive) | #423 | HKDF salt adds a random per-file salt so a run suspended twice never reuses a key with the counter nonces; stronger, same behaviour |
| 2026-12-10 | SU-R10 | A | coordinator (harness drive) | #423 | Scenario `stopping-a-suspended-run-drops-its-snapshot` lands in wave 4 with the runner step that checks `suspend/` is empty; it cannot fail for the right reason before that |
| 2026-12-10 | SU-R5, R8, R9 | A | coordinator (harness drive) | #423 | The receipt lines live in an additive `suspend.lines` section (a list of strings, like `pages` and `appCalls`), read from a small `run_suspend_note` table that vamd writes at park and resume; there is no receipt notes list to join. Same texts as the spec, one line per event |
| 2026-12-10 | SU-R6 | A | coordinator (harness drive) | #423 | The decrypted memory file is mode 0644 inside the 0700 run folder under the new session's state folder, because the jailed VMM refuses a memory file it cannot read or that is group-writable; it is deleted as soon as the machine is up |
| 2026-12-10 | SU-R6, R8 | A | coordinator (harness drive) | #423 | A decision that arrives while the park is still writing (row `WRITING`) waits up to 120 s for the write to end, then resumes from the snapshot or falls back; it never dials the paused VM. If the write failed it waits for the old machine to stop. A wait that runs out falls back like every other failure: the VM is taken down, the snapshot dropped, the run resumes on a fresh VM and the receipt says `suspend fell back` |
| 2026-12-10 | SU-R10, R11 | A | coordinator (harness drive) | #423 | The forget hook sits where vamd answers a hosted `remember` call (the broker answer reports `Forgot f_...`), and the run end hook sits in the transaction that records the end (`update_run_state`, `complete_run_with_result`) with a sweep as the safety net; runner steps `remove-snapshot` and `suspend-dir-empty` are added for the scenarios |
| 2026-12-10 | SU-R16 (new) | B | coordinator (harness drive), from security review finding F5 | resume PR | VM state and kept disk were left in plaintext and unbound to the run; now sealed like the memory file, with the file role bound in |
| 2026-12-10 | SU-R6, R13 | A | coordinator (harness drive) | #434 | Wording after SU-R16: the kept disk is decrypted into place; startup also removes decrypted leftovers of a resume cut short |
| 2026-12-11 | SU-R10 | A | coordinator (harness drive) | #434 | The stop scenario expects today's stop result (run FAILED, error "stopped by user", per api/stop.rs), not a STOPPED state that a parked run never gets |
| 2026-12-11 | SU-R6 | A | coordinator (harness drive) | #434 | Replaces the 0644 note above: the decrypted memory and state stay 0600 and are staged into the jail owned by the jail uid (`Vmm::stage_suspended_restore`); the kept disk is staged under the session-drive name the snapshot records, so the resume patches no drive. An unjailed node cannot resume a snapshot (the recorded drive path is the old session's) and always falls back (SU-R8) |
| 2026-12-11 | SU-R2, R3, R16 | A | coordinator (harness drive) | #434 | The park reaches the running VMM through its API socket (an adopted handle attaches; it never stops the VM on drop). Sealing uses ring's AES-256-GCM, same format, nonces, AAD and keys as before, fast in debug builds too |
| 2026-12-11 | SU-R6, R8, R10 | A | coordinator (harness drive) | #434 | Runner step `wait-suspended` replaces the fixed sleep: it waits up to 90 s (the keep-warm sweep runs once a minute) for a sealed snapshot folder |
| 2026-12-11 | SU-R2, R14 | A | coordinator | review fixes for #455 | A park's snapshot row is written only while the run still waits on an undecided approval on that session (checked in the same lock as the insert); a decision that came first leaves the VM alone (no snapshot, no shutdown). The session's disk is hard-linked into the snapshot folder, not moved, so a settle that fails keeps it in the recovery tree. The snapshot is kept only once the VMM is confirmed gone after its shutdown (pid gone, or its start time changed); otherwise the run parks the old way |
| 2026-12-11 | SU-R6, R8 | A | coordinator | review fixes for #455 | A resumed run's new session keeps the run's pinned image and size, so the snapshot is checked against that machine's golden key. A decision never resumes into a VM the park is still taking down: it takes the VM down (bounded wait) and resumes on a fresh VM, and fails the run when the VM cannot be confirmed down. A boot that ends after claiming the snapshot (`RESUMING`) but before loading it drops the snapshot, with the receipt line `suspend fell back: the session did not boot` |
| 2026-12-11 | SU-R2, R8, R14 | A | coordinator | review fixes for #455 (second review) | A park that goes the old way with `VAMD_SUSPEND` on (a skipped write, such as a golden key that could not be read, or a failed write) holds a park-in-progress marker, a `WRITING` row with no snapshot written under the same approval check, until its old teardown is over; a decision waits for it as for a write, and a decision that came first leaves the VM alone. After the row goes, a decision resumes only once the parked session is terminated (`TERMINATING` is not enough). A suspend teardown that cannot confirm the VMM's exit marks the session, and every later teardown of it (the old park's, a decision's) keeps the CID and the workspace until the exit is confirmed |
| 2026-12-11 | SU-R6, R8 | A | coordinator | review fixes for #455 (second review) | A resume copies the run's pinned image only when the node still holds it; otherwise the snapshot is dropped with `suspend fell back: the run's image is no longer on the node` and the run resumes on the image today's resume picks |
| 2026-12-11 | SU-R13 | A | coordinator | review fixes for #455 (second review) | A vamd whose database did not open (and that runs on the in-memory fallback store) deletes no snapshot folder for having no row, at start or in the sweep; decrypted leftovers still go |
| 2026-12-27 | SU-R11 | B | Roshan (ME1 spec) | ME1 | A replaced fact, and a forget or replace that could not finish, drop the snapshots too (ME-R108, ME-R113, `spec/features/memory/10-repairs.md`). |
