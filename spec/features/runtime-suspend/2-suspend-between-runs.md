---
feature: Suspend and resume
code: SU
lane: runtime-suspend (branch feat/runtime-suspend)
phase: SU2
status: shipped
shipped: 2026-12-11 (lane release feat/runtime-suspend to main)
verified: 2026-12-11, PR #446 (777afcac) and PR #447 (19f06667) merged into the lane; both follow-up scenarios green on the microVM job
approved_by: coordinator for Roshan (owner), 2026-12-10 21:18Z, under the harness drive (switch off by default; disk-matches-newest-commit rule; two PRs)
design: design/runtime-suspend.md (§8 SU2; §3, §5, §6 as for SU1)
tracker: .cursor/workstreams/runtime-suspend.md
new_routes: []
locked_decisions_relied_on:
  - H3 (approved 2026-12-09): suspend replaces "one run, one VM"; today's path is the fall-back; snapshots encrypted; erase and forget drop them
  - SU1 (spec 1-suspend-parked-runs.md): snapshot store, sealing (SU-R3, R16), resume path, fall-backs, receipt lines, drops
  - Every round that ran a tool that may write files gets a turn commit (turn_commit.rs); a stop settles at the newest complete one
depends_on: SU1 verified. The M12 erase hook is NOT needed to build: SU2 has its own switch, off by default; turning it on by default waits for M12
---

# SU2: Suspend between runs

## Intent

When a run ends, the node can save its VM instead of shutting it down. The next run in the same
thread, for the same agent and workspace, starts on that saved machine, so what the agent loaded or
started is still there. Every failure falls back to today's fresh VM. Behind its own switch
`VAMD_SUSPEND_BETWEEN_RUNS`, off by default.

## Out of scope

- Turning it on by default (waits for the memory erase hook M12).
- Diff snapshots, lazy memory, warm pool (SU3, SU4); fork.
- Any new route, built-in tool, guest message or app change.
- Sharing a snapshot across threads, agents or workspaces.

## Allowed routes

None. Reuses SU1's `bootPath: suspended`, receipt lines and settings, plus one new setting.

## Requirements

**SU-R17.** WHEN `VAMD_SUSPEND_BETWEEN_RUNS` is unset or `0`, or `VAMD_SUSPEND` is off, THE SYSTEM SHALL end runs exactly as today and SHALL write no between-runs snapshot.
Scenario: hermetic test `between_runs_off_ends_as_today` (no node config, `VAMD_SUSPEND` alone, and `VAMD_SUSPEND_BETWEEN_RUNS` alone: no pause, no `create_snapshot`, no row, no folder, no receipt line, the VMM shut down as before)
Status: met

**SU-R18.** WHEN both switches are on and a run ends `succeeded` on a microVM session that SU-R5's checks allow and the run's turn commits were not refused (fewer than `MAX_TURN_COMMITS_PER_RUN`), THE SYSTEM SHALL, in `finalize_run_session` in place of the VM stop: pause the VM; read the live workspace manifest from the paused image; and only if it equals the manifest of the run's newest complete turn commit, write and seal a snapshot as SU1 does (SU-R2, R3, R16), kill the VMM, and settle the workspace with the normal end (`Live`) disposition; the receipt, outbox and `head_after` publish as today. If the manifests differ, it SHALL resume the VM and end the run exactly as today (guest Shutdown). Known limit: the live manifest is the host's view of the paused image, and nothing syncs or freezes the guest's filesystem before the pause, so a guest write still in the guest's page cache is not compared and can be kept with the machine (documented in `runtime/workflow.md`; closing it needs a guest sync-and-freeze path).
Scenario: `a-follow-up-runs-on-the-machine-the-last-run-left` (new); hermetic tests `run_end_writes_a_between_runs_snapshot` (new; pause, `create_snapshot`, kill in that order and never a resume; sealed files; HEAD and receipt as a live end) and `a_write_after_the_last_commit_ends_as_today` (new; a file changed after the newest commit makes the manifests differ, no snapshot, no file lost)
Status: met

**SU-R19.** WHEN a run ends any other way (failed, stopped, budget, a round without a complete commit, an ineligible session), THE SYSTEM SHALL end it as today and keep no between-runs snapshot for it; the receipt of the ending run SHALL say `suspend skipped: <reason>` for the SU-R5 reasons, `commit limit reached` and `files changed after the last commit`; a clean suspend SHALL add `suspended for the next run` to it.
Scenario: hermetic test `only_clean_ends_are_suspended` (new; failed run, a stop recorded before the end, `commit limit reached`, a round with no complete commit, storage profile and node limit, each with its receipt line or none). Process mode and a background worker cannot be built hermetically; `suspend::tests::each_ineligible_reason_is_named` covers them on the check itself, and app session on the same check.
Status: met

**SU-R20.** WHEN a between-runs snapshot is written, THE SYSTEM SHALL record it in `run_suspend` with new columns `kind` (`parked` or `between_runs`; SU1 rows are `parked`), `thread_ref`, `agent_id`, `workspace_id` and `person_id`, and `workspace_head` = the run's `head_after`; a unique index SHALL keep at most one `between_runs` row per thread, and writing one SHALL delete the thread's older one. A between-runs row is not deleted when its run ends (SU1's terminal-state drop applies to `parked` rows only). `expires_at` = end time + `VAMD_SUSPEND_TTL_SECS` (no reservation exists between runs).
Scenario: hermetic tests `one_between_runs_snapshot_per_thread` (new; one row and folder per thread, the older one replaced, a parked row dropped at its run's end and a between-runs row not) and `a_table_made_by_su1_is_migrated_in_place` (new)
Status: met

**SU-R21.** WHEN a new run's session is created and its thread has a usable between-runs snapshot (same agent and workspace; SU-R6's checks, with workspace HEAD equal to the one recorded), THE SYSTEM SHALL claim it atomically (`SUSPENDED` → `RESUMING`; a second run starting at once finds it claimed and boots as today), choose it as a third restore source where the golden candidate is chosen today, boot from it as SU-R6 and R7 do (`bootPath: suspended`), reseed the guest with the new session's identity and lease generation (the ended run's grants stay revoked), send the new run's task (not a resume), delete the snapshot, and the receipt SHALL say `resumed from suspend` with its age.
Scenario: `a-follow-up-runs-on-the-machine-the-last-run-left` (new; the second run's shell finds a marker the first run left in guest tmpfs); hermetic tests `follow_up_boots_from_the_threads_snapshot` (new; reseed carries the new identity, an old grant is refused) and `two_runs_at_once_claim_one_snapshot` (new)
Status: met

**SU-R22.** WHEN such a start cannot use the snapshot (any SU-R8 reason, a different agent or workspace, the workspace HEAD moved because another run or an App call changed it), THE SYSTEM SHALL delete it and boot as today, and the receipt SHALL say `suspend fell back: <reason>`.
Scenario: `a-follow-up-after-the-workspace-moved-starts-fresh` (new); hermetic test `between_runs_falls_back_on_each_reason` (new)
Status: met

**SU-R23.** WHEN the thread is deleted, the agent is deleted or revoked, the Space is erased, or a memory forget is recorded for the person (matched by the row's `person_id`), THE SYSTEM SHALL delete the thread's between-runs snapshot; expiry, node cap, startup cleanup and the orphan sweep SHALL treat it as SU1 snapshots (SU-R12, R13).
Unproven: hermetic test `between_runs_snapshots_are_dropped` (new; includes the node cap)
Status: met

**SU-R24.** WHEN the change ships, THE SYSTEM SHALL document `VAMD_SUSPEND_BETWEEN_RUNS` next to the other suspend settings and say in `runtime/workflow.md` that a follow-up can start on the last run's machine, and that the default stays off until the memory erase hook.
Unproven: docs; `cargo run -p vam-e2e -- check` passes.
Status: met

**SU-R25.** WHEN a stop arrives while a run's end is writing its between-runs snapshot, THE SYSTEM SHALL finish or drop the write, keep no snapshot, and end the run as stopped as today.
Scenario: hermetic test `stop_during_the_end_write_keeps_no_snapshot` (new; the stop is recorded inside the VMM's `create_snapshot`: the VM is resumed, no row, no folder, the end goes on as today)
Status: met

## Notes

- Ending a run with a snapshot adds the seal time (about a second per GiB) to the end; the receipt publishes after it.
- An App call between runs moves HEAD, so the follow-up falls back (SU-R22).

## Scenarios

`needs: firecracker`, mock replies, vamd with `VAMD_SUSPEND=1` and `VAMD_SUSPEND_BETWEEN_RUNS=1`, advisory `firecracker` job.

- `a-follow-up-runs-on-the-machine-the-last-run-left`: run 1 writes a marker to `/tmp` and ends; run 2 in the same thread reads it; run 2's `session.booted` has `bootPath: suspended`; receipt has `resumed from suspend`.
- `a-follow-up-after-the-workspace-moved-starts-fresh`: as above, but a run in another thread of the same agent and workspace writes a file in between; run 2 does not find the marker; receipt says `suspend fell back`.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-11 | SU-R20 | A | coordinator (harness drive) | SU2 PR 1 | The unique index is on (`workspace_id`, `thread_ref`): a `thread_ref` such as `main` is only unique inside its Space, so the pair is the thread. Writing a snapshot refuses (the run ends without one) while a resume holds the thread's older row |
| 2026-12-11 | SU-R18 | A | coordinator (harness drive) | SU2 PR 1 | The two manifests are compared by their files hash (the hash that ignores the conversation), the live one read from the paused image by the safe reader and the commit's from its turn copy, as a stop resolves it. A run with no complete commit compares with the HEAD it started from, as a stop does |
| 2026-12-11 | SU-R18 | A | coordinator (harness drive) | SU2 PR 1 | The session's disk image is hard-linked (copied when a link is not possible) into the snapshot folder, not moved: the end reads the image to settle the workspace after the VMM is killed, and the settle then reclaims the session folder. The three files are sealed before the kill, and the row becomes `SUSPENDED` after the settle, once `head_after` is known and before the result is published |
| 2026-12-11 | SU-R25 | A | coordinator (harness drive) | SU2 PR 1 | A stop recorded for the run while its end writes, or before the row is marked, drops the snapshot and the end goes on as today; a run that already succeeded keeps that result, as for any stop that comes after the run finished |
| 2026-12-11 | SU-R21 | A | coordinator | review fixes for #455 | The kept machine's guest is reseeded with a lease generation above the highest the last run was given (its guest never lowers its fence), not the golden restore's 2; a golden or pooled VM keeps 2 |
| 2026-12-11 | SU-R18 | A | coordinator | review fixes for #455 | Known limit, documented in `runtime/workflow.md`: the check reads the host's view of the image, and nothing syncs or freezes the guest before the pause, so an unflushed guest write can be kept. A guest sync-and-freeze path is needed to close it; until then `VAMD_SUSPEND_BETWEEN_RUNS` stays off by default and is documented as unsafe where that matters |
| 2026-12-11 | SU-R18 | A | coordinator | review fixes for #455 (second review) | Wording: the requirement no longer says the commit's manifest was taken with the guest frozen; it states the documented limit (an unflushed guest write can be kept). A kill of the paused VM whose exit is not confirmed keeps no machine (`suspend skipped: the VM's exit was not confirmed`) and runs the old teardown once more in the same end, which releases the CID and settles the workspace only once the VMM is confirmed gone; when it is not, the end stops as for any failed teardown |
