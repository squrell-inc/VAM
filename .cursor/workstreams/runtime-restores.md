# Runtime restores (harness lane 6)

Branch `feat/runtime-restores`. Design `design/runtime-restores.md`. Spec code `RR`.

## Locked decisions

- The host never reaches a guest by CID; `sessions.guest_cid` is the host's slot. A golden-restored guest keeps the baked CID (design §2).
- No per-node restore limit in the first cut; the session cap applies (design §10 answer 3).

## Phases

- [x] RR1 Concurrent golden restores (verified 2026-12-10, PR #408; firecracker scenario passed on CI) — spec `spec/features/runtime-restores/1-concurrent-golden-restores.md`. One wave (size S): manager slot change, hermetic tests `two_golden_restores_run_at_once` and `failed_restore_boots_cold_on_the_same_slot`, scenario `two-sessions-restore-from-the-golden-snapshot-at-once`, docs.

## Later, tracked

- Restore time under load in the bench.
- A `queued` state when the node is full (agent-runtime V.5).
- Warm pool, suspend and resume (lane 13, `feat/runtime-suspend`).
