---
feature: Concurrent restores
code: RR
lane: runtime-restores (branch feat/runtime-restores)
phase: RR1
status: shipped
shipped_at: 2026-12-10
approved_by: coordinator for Roshan (owner), 2026-12-10 09:34Z, under Roshan's 2026-12-09 delegation for the harness lanes
design: design/runtime-restores.md (§3 flow, §4 Data, §6 safety, §7 failure paths, §9 RR1, §10 answers 1-3)
new_routes: []
locked_decisions_relied_on:
  - Golden snapshot restore onto the session's own vsock socket (vsock_override), cold-start.md
  - The instance id, not the CID, binds a guest to its session (vam-vsock/src/host.rs:237-252); a golden restore skips the registration handshake and is reseeded instead
  - One run, one VM (H3) is unchanged
---

# RR1: Concurrent golden restores

## Intent

Every session on a node with a golden snapshot restores from it, even while other restored
sessions are alive. Today the restore reserves the baked guest CID 3 in the node's CID allocator,
so a second restore finds it taken and boots cold (`manager.rs:1568-1584`). After RR1 a golden
session takes a free slot from the allocator, the same way a cold boot does; the guest inside
the VM keeps CID 3 from the snapshot. The host never addresses a guest by CID (each VM has its own
vsock Unix socket), so the slot is bookkeeping only.

## Out of scope

- Warm pool, suspend and resume, fork (lane 13).
- A per-node limit on restores at once, or a `queued` state (design §10 answer 3; tracked later).
- Renaming `sessions.guest_cid` (design §10 answer 1).
- Bench numbers for restore under load; process mode (it has no snapshots).

## Allowed routes

None. No route, event, tool, CLI or receipt change.

## Requirements

**RR-R1.** WHEN a session starts on a node with a golden snapshot for its image and size, THE SYSTEM SHALL take the session's slot from the CID allocator with `allocate()` (as a cold boot does) and SHALL NOT reserve the snapshot's baked guest CID.
Scenario: `two-sessions-restore-from-the-golden-snapshot-at-once` (new); hermetic test `two_golden_restores_run_at_once` (new)
Status: met

**RR-R2.** WHEN a golden session is already running and a second session starts for the same golden snapshot, THE SYSTEM SHALL restore the second one too (`session.booted` with `data.bootPath: restore`), and both SHALL reach Running.
Scenario: `two-sessions-restore-from-the-golden-snapshot-at-once` (new); hermetic test `two_golden_restores_run_at_once` (new)
Status: met

**RR-R3.** WHEN a golden restore succeeds, THE SYSTEM SHALL record the allocated slot (not the baked CID) in `sessions.guest_cid` through `record_vmm`, so two live golden sessions hold different values and the unique index `idx_sessions_active_cid` is never hit. The column's doc comment SHALL say it holds the host's slot, and that a golden-restored guest itself runs the baked CID.
Scenario: hermetic test `two_golden_restores_run_at_once` (new; asserts two different `guest_cid` values on the Running rows)
Status: met

**RR-R4.** WHEN a golden restore or its reseed fails, THE SYSTEM SHALL boot cold on the same slot it allocated for the restore (no second allocation, no leaked slot), and SHALL release that slot if the cold boot also fails.
Unproven: failure path; hermetic tests `failed_restore_boots_cold_on_the_same_slot` (new; mock VMM fails `load_snapshot`, asserts a cold boot (`configure_hardware`), `guest_cid` equals the slot, and the allocator holds exactly one slot) and `failed_restore_and_failed_cold_boot_release_the_slot` (new; both boots fail, the allocator ends empty)
Status: met

**RR-R5.** WHEN a session was restored from the golden snapshot, THE SYSTEM SHALL reseed the guest before session brokers start and before the session is marked Running, and a session whose reseed fails SHALL NOT run on the restored VM.
Unproven: ordering already true on main (`manager.rs:1863`); kept by hermetic test `two_golden_restores_run_at_once` (each restored session's mock guest receives a reseed before the session is Running)
Status: met

**RR-R6.** WHEN the network mode leases a TAP device, THE SYSTEM SHALL derive the subnet from the session's slot, so two live golden sessions get different subnets.
Unproven: TAP mode is not provisioned on CI nodes (default mode is brokered egress); covered by reading `manager.rs` (subnet from `cid - 3` where `cid` is now the slot) and the unit test `golden_sessions_get_distinct_subnets` (new, mock net adapter) if the manager exposes the subnet; otherwise noted unproven in the PR.
Status: met (unproven by test: TAP mode is not provisioned on CI; the subnet is derived from `cid`, which is now the slot, `manager.rs` IPAM step; the unit test was not added because the manager does not expose the subnet)

**RR-R7.** WHEN vamd restarts with live golden sessions, THE SYSTEM SHALL re-reserve each live row's slot during reconciliation, with no special case for golden sessions.
Unproven: existing behaviour (`reconcile.rs:178-180`) now covers golden rows because their slot is unique; existing reconcile tests still pass.
Status: met

**RR-R8.** WHEN the change ships, THE SYSTEM SHALL have its docs say so: `docs/src/content/docs/architecture/cold-start.md` describes concurrent restores (and `proves:` lists the new scenario), and `design/agent-runtime.md` marks gap A16 as fixed by RR1.
Unproven: docs; checked by the spec review.
Status: met

## Scenarios

- `two-sessions-restore-from-the-golden-snapshot-at-once` (new, `needs: firecracker`, mock replies, runs in the advisory `firecracker` CI job, no model cost). Two `agent-with-shell` agents under aliases. Agent A runs `sleep 8` so its VM stays alive; while A's run is `running`, agent B is asked. Both runs' `session.booted` carry `data.bootPath: restore`; both runs succeed.
- `vm-restores-from-the-golden-snapshot` (existing) still passes.

## Spec changes

Class A only: RR-R4 names a second hermetic test for its release clause and checks the cold boot by the mock's `configure_hardware` rather than the event. (RR-R6's optional unit test `golden_sessions_get_distinct_subnets` was not added; the spec allowed noting it unproven.)
