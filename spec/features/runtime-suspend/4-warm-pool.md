---
feature: Suspend and resume
code: SU
lane: runtime-suspend (branch feat/runtime-suspend)
phase: SU4
status: shipped
shipped: 2026-12-11 (lane release feat/runtime-suspend to main)
verified: 2026-12-11, PR #450 (3e711070) and PR #451 merged into the lane; every requirement met; a-run-starts-on-a-warm-pool-vm green on the microVM job
approved_by: coordinator under Roshan's standing harness-drive permission, 2026-12-11 06:27Z (VAMD_WARM_POOL default 0 approved as an operator setting)
design: design/runtime-suspend.md (§8 SU4 "Warm pool")
tracker: .cursor/workstreams/runtime-suspend.md
new_routes: []
new_settings:
  - VAMD_WARM_POOL (number of pooled VMs, default 0 = off)
locked_decisions_relied_on:
  - H3 (approved 2026-12-09) and the approved lane design: the warm pool comes last; the brief and identity are given at lease time
  - RR1 (design/runtime-restores.md): a golden restore takes a free slot and loads onto a per-session vsock path; the guest keeps CID 3
  - SU1 to SU3 (specs 1-3 in this folder): restore sources, reseed, dirty-page tracking and the golden memory identity
depends_on: SU3 built
---

# SU4: Warm pool

## Intent

A golden restore takes about 225 ms, and about 100 ms of that is spawning the VMM, staging the files and
loading the snapshot. These steps do not depend on the run. Do them ahead of time for a few VMs, kept
paused, with no workspace and no identity. A new run then takes a pooled VM and only patches its own
workspace drive, resumes it and reseeds it. Off by default. Every failure boots as today.

## Out of scope

- Pools for sizes or images other than the node's default golden key. Later, tracked.
- Claims from paths other than a new run started through `POST /v1/runs`: follow-ups, App runs and
  resumes boot as today. Later, tracked.
- Sizing the pool automatically (by load or time of day), and any pool route, metric route or UI.
- Any change to a locked decision, route, tool or guest message.

## Requirements

**SU-R31.** WHEN `VAMD_WARM_POOL` is N > 0 on a microVM node with golden restore on and the default golden snapshot ready, THE SYSTEM SHALL keep up to N pooled VMs. Each is spawned, staged and loaded paused from that snapshot under a session id made ahead of time (the same `sess-run-` form a run gets), onto that session's vsock path, with its own CID slot and the golden lease of its key. No data drive is patched, no guest is reseeded, and nothing is resumed. WHEN N is 0 or unset, nothing SHALL change.
Scenario: hermetic test `the_pool_fills_paused_vms_without_identity` (new; mock VMM records spawn, stage, load and no patch, resume or reseed); hermetic test `no_pool_when_the_switch_is_off` (new)
Status: met

**SU-R32.** WHEN a run started through `POST /v1/runs` needs a VM of the default golden key and a pooled VM is ready, THE SYSTEM SHALL take exactly one pooled VM atomically. The run's session uses the pooled session id. Its data drive is patched, the VM is resumed and reseeded with the run's identity and lease generation, the session boots with `session.booted` path `warm-pool`, and one replacement is filled in the background.
Scenario: `a-run-starts-on-a-warm-pool-vm` (new, firecracker; nodeEnv `VAMD_WARM_POOL: "1"`; checks the boot path and that the run succeeds); hermetic test `two_runs_at_once_take_two_pool_vms_or_one_and_a_restore` (new)
Status: met

**SU-R33.** WHEN a claim fails at any step (patch, resume or reseed), THE SYSTEM SHALL kill that pooled VM, free its slot and boot the same session by today's golden restore (or cold boot) under the same session id, and log `[pool] claim fell back: <reason>`. The run SHALL not fail because of the pool.
Scenario: hermetic test `a_failed_claim_boots_as_today` (new)
Status: met

**SU-R34.** WHEN the default golden key changes (re-bake or eviction), `VAMD_WARM_POOL` is lowered, the node shuts down, or a session needs a slot and none is free, THE SYSTEM SHALL kill pooled VMs (only as many as needed for a slot) and free their slots and leases. At vamd start, pooled VMs left by an earlier process SHALL be killed and their session ids SHALL never be used.
Scenario: hermetic tests `the_pool_drains_on_a_new_golden_key` and `a_session_takes_a_pool_slot_when_the_node_is_full` (new)
Status: met

**SU-R35.** WHEN `VAMD_SUSPEND=1`, a pooled VM SHALL load with `track_dirty_pages`, and the golden memory identity SHALL be read before its load and checked at claim, as SU-R26 and SU-R29 do for a golden restore. A claimed session then parks as a diff (SU-R27). WHEN the identity no longer matches at claim, the claim SHALL fall back (SU-R33).
Scenario: hermetic test `a_pool_vm_claimed_with_suspend_on_parks_as_a_diff` (new)
Status: met

**SU-R36.** WHEN the change ships, THE SYSTEM SHALL describe `VAMD_WARM_POOL` in `orchestrator/overview.md` (configuration), and say in `architecture/cold-start.md` what a pooled VM holds before a claim (no workspace, no identity, paused), what it costs (RAM and a slot each), and that it is off by default.
Unproven: docs; `cargo run -p vam-e2e -- check` passes.
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-11 | SU-R33, R34 | A | coordinator | review fixes for #455 | A pooled VM's pid is signalled only while its start time is the one read at the fill (else only its files are cleaned), and a stop counts only once the exit is confirmed: an unconfirmed one keeps its slot allocated and its record in `warm-pool.json`, and a claim that falls back on it fails the session instead of booting under the same id. A drain keeps the record until the stop is over; startup reports stopped, gone and still-running VMs apart and keeps the records of the last. The mock pid 12345 is trusted only in tests |
| 2026-12-11 | SU-R33, R34 | A | coordinator | review fixes for #455 (second review) | A pid whose start time cannot be read is unknown, not gone: it is not signalled, and the VM keeps its slot, lease and record as for an unconfirmed stop. Left-over VMs whose exit startup cannot confirm have their slots reserved before any session is admitted, and the pool, when on, keeps their records in `warm-pool.json` until a later start confirms the exit |
