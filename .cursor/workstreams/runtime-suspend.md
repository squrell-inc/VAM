# Workstream: Suspend and resume (harness lane 13)

```yaml
status: active
slug: runtime-suspend
current_phase: SU1
design_docs:
  - design/runtime-suspend.md
  - spec/features/runtime-suspend/
  - docs/src/content/docs/runtime/workflow.md
  - docs/src/content/docs/architecture/cold-start.md
```

## Goal

A run parked on a person keeps its machine: at keep-warm end the node saves the VM (memory
included, encrypted) and the decision resumes the run on it, with today's fresh-VM resume as the
fall-back. Later phases: suspend between runs (SU2), smaller snapshots (SU3), warm pool (SU4).

## Out of scope

- Fork; keeping snapshots across kernel, rootfs, Firecracker or size changes.
- New routes, built-in tools or guest messages.

## Locked decisions

1. H3 (owner, 2026-12-09): suspend replaces "one run, one VM", today's path is the fall-back,
   snapshots are encrypted, erase and forget drop them, expiry never past the erase promise.
2. SU1 is off by default (`VAMD_SUSPEND=0`) until the memory erase hook (M12) lands.
3. A suspended resume takes a free allocator slot, as RR1 makes golden restores do; SU1 restore
   waves wait for RR1 on main.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Phase SU1 — Suspend parked runs

**Goal:** spec `spec/features/runtime-suspend/1-suspend-parked-runs.md` (SU-R1..R15).
**Depends on:** RR1 on main for wave 3.
**Plan:** approved 2026-12-10 (coordinator, harness drive).
**Exit:** every SU-R met; the three scenarios active (advisory `firecracker` job green); spec `verified`.

**Scenario delta**

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `a-parked-run-resumes-on-its-own-machine` | new | firecracker | `org-admin`, agent with shell and a gate with short `keepWarm` | SU-R2, R6, R7, R9 |
| `a-parked-run-falls-back-when-its-snapshot-is-gone` | new | firecracker | same | SU-R8 |
| `stopping-a-suspended-run-drops-its-snapshot` | new | firecracker | same | SU-R10 |

**Items** (each cites the requirements it delivers)

- [x] `SU-1.1` store and files (`crates/vam-orchestrator/src/suspend.rs`, new): `run_suspend` table, states, chunked AES-256-GCM with HKDF key from the secrets master key, folder 0700, delete helpers, startup cleanup, orphan and expiry sweep wired into vamd's sweeper (pattern: `hook_context.rs`). SU-R3, R4, R12, R13.
- [x] `SU-1.2` park: in `sweep_keep_warm` (`manager.rs`), with `VAMD_SUSPEND` and the eligibility checks: pause, `create_snapshot`, move the session image, kill the VMM, settle at the last complete turn commit, release and reserve as today; any failure parks the old way. SU-R1, R2, R5, R14.
- [x] `SU-1.3` resume: when the decision boots the new session, try the run's snapshot before golden (`golden.rs` restore path, RR1 slot), kept disk, vsock override, reseed, `bootPath: suspended`; each fall-back reason deletes and boots as today; receipt lines. Guest change in `vam-runtime` only if the reseed needs it. SU-R6, R7, R8, R9.
- [x] `SU-1.4` drops and docs: delete on every terminal state, run delete, Space erase (`app_retention::erase_space_rows`) and recorded memory forget; docs and settings; scenarios to `active`. SU-R10, R11, R15.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| 0 | scenarios | — (pending) | vam | Sonnet low | 30 min | — | [x] |#423 |
| 1 | SU-1.1 | hermetic tests R3, R4, R12, R13 | vam | Sonnet medium | 60 min | 0 | [x] |#423 |
| 2 | SU-1.2 | hermetic tests R1, R2, R5, R14 | vam | Sonnet high (VM lifecycle) | 90 min | 1 | [x] |#425 |
| 3 | SU-1.3 | resume and fall-back scenarios; tests R6-R9 | vam | Sonnet high (VM lifecycle) | 90 min | 2, RR1 on main | [x] |#434 |
| 4 | SU-1.4 + runner steps (remove snapshot folder, `suspend/` empty) | stop scenario (written here); tests R10, R11; docs R15 | vam | Sonnet medium | 60 min | 3 | [x] |#434 |

CI lines: waves 1-2 `CI: tests=vam-orchestrator`; waves 3-4 `CI: scenarios=a-parked-run-resumes-on-its-own-machine,a-parked-run-falls-back-when-its-snapshot-is-gone,stopping-a-suspended-run-drops-its-snapshot lane=yes`.

**Open questions** (each with a default)

- Where the receipt lines go: resolved in wave 3. No receipt notes list existed, so the lines are an additive `suspend.lines` receipt section read from the `run_suspend_note` table (spec change row).
- If the guest needs a change for the reseed (wave 3): resolved. It did (`vam-runtime` keeps its drive and background tasks across a restore of its own snapshot and drops dead tasks, guest unit tests added): rebuild the guest image. Default was: make it with a guest unit test and add "rebuild the guest image" to the deploy note.
- Resolved in wave 3 (`settle_park_write`, waits on the `WRITING` row). Wave 3 must handle a decision that arrives while the park is writing (row `WRITING`, VM paused): wait for the park to finish, then resume from the snapshot, or fall back; never resume into the paused VM the sweeper is about to kill. The suspend write also runs inline in the manager loop; keep it short or move it off the loop.
- Microvm findings (fixed in #434 before merge): an adopted VMM handle had no API client, so the park could not pause the VM; a run snapshot needs its own jail staging (memory and state owned by the jail uid, kept disk at the recorded session-drive name); debug-build sealing was too slow with the pure Rust cipher (now ring); the sweep runs once a minute (runner step `wait-suspended`). Follow-up: an unjailed node always falls back at resume (recorded drive path is the old session's).
- SU1 VERIFIED 2026-12-11. Deploy note: rebuild the guest image (vam-runtime change); `VAMD_SUSPEND` stays off by default.
- Resolved in wave 3 (`run_suspend_note`). Wave 3 must persist the `suspend skipped: <reason>` reason for the receipt (wave 2 only logs it; no receipt notes list exists).
- Background-work eligibility is a stub (`background_work: false`): no background process or worker state exists yet (design/long-work.md is design only). Wire it when that lands.

### Phase SU2 — Suspend between runs

**Goal:** spec `spec/features/runtime-suspend/2-suspend-between-runs.md` (SU-R17..R25), behind `VAMD_SUSPEND_BETWEEN_RUNS` (off by default until M12).
**Depends on:** SU1 verified.
**Plan:** approved 2026-12-10 (coordinator for the owner, harness drive; two PRs).
**Exit:** every SU-R met; the two scenarios active (advisory `firecracker` job green); spec `verified`.

**Scenario delta**

| Scenario | Change | Layer | Given | Why |
|---|---|---|---|---|
| `a-follow-up-runs-on-the-machine-the-last-run-left` | new | firecracker | `org-admin`, `agent-with-shell` | SU-R18, R21 |
| `a-follow-up-after-the-workspace-moved-starts-fresh` | new | firecracker | same | SU-R22 |

**Items** (each cites the requirements it delivers)

- [x] `SU-2.1` run-end write (`suspend_end.rs`, `finalize_run_session`, `manager.rs`, `suspend.rs`): `VAMD_SUSPEND_BETWEEN_RUNS`; `run_suspend` gains `kind`, `thread_ref`, `agent_id`, `workspace_id`, `person_id` (migrated in place) and one between-runs row per thread; at a clean end pause the VM, compare the paused image's files hash with the newest complete turn commit's, snapshot and seal when equal, kill with no guest `Shutdown`, settle as a live end, record `head_after`; any other answer ends as today with a receipt line. SU-R17, R18, R19, R20, R25.
- [x] `SU-2.2` next-run restore (`manager.rs` create path, `golden.rs`): claim the thread's snapshot atomically as a third restore source, reseed with the new identity, send the new task, delete the snapshot; fall-backs with `suspend fell back`; drops on thread, agent, Space and forget; docs. SU-R21, R22, R23, R24.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| 0 | scenarios | — (pending) | vam | Sonnet low | 30 min | — | [x] | |
| PR1 | SU-2.1 | hermetic tests R17-R20, R25 | vam | Sonnet high (VM lifecycle) | 90 min | 0 | [x] | #446 |
| PR2 | SU-2.2 | both scenarios; tests R21-R23; docs R24 | vam | Sonnet high (VM lifecycle) | 90 min | PR1 | [x] | #447 |

CI lines: PR1 `CI: tests=vam-orchestrator`; PR2 `CI: scenarios=a-follow-up-runs-on-the-machine-the-last-run-left,a-follow-up-after-the-workspace-moved-starts-fresh lane=yes`.

**Open questions** (each with a default)

- The one-per-thread index is on (`workspace_id`, `thread_ref`), because a `thread_ref` such as `main` is only unique inside its Space. Default: keep it; the spec's "per thread" reads the same.
- SU2 VERIFIED 2026-12-11 (#446, #447). The e2e suspend steps now look only at folders made since the scenario started (an SU2 follow-up leaves a between-runs snapshot behind on the shared node).
- A stop recorded while a run's end writes its snapshot (SU-R25) drops the snapshot; the run is already `succeeded` and keeps that result, as any stop that comes after a run finished does today.


### Phase SU3 — Smaller snapshots (diff against the golden base)

**Goal:** spec `spec/features/runtime-suspend/3-diff-snapshots.md` (SU-R26..R30), behind `VAMD_SUSPEND` (off by default).
**Depends on:** SU1 verified, SU2 built.
**Plan:** approved 2026-12-11 05:00Z (coordinator for the owner, harness drive; two PRs).
**Exit:** every SU-R met; spec `verified`.

**Items** (each cites the requirements it delivers)

- [x] `SU-3.1` diff write (`golden.rs`, `manager.rs`, `suspend.rs`): `track_dirty_pages` on golden restore while `VAMD_SUSPEND=1`; `Diff` snapshot for golden-restored sessions with the golden key on the row; sparse-aware sealing with offsets in the chunk AAD and a bumped format version. SU-R26, R27, R28.
- [x] `SU-3.2` diff resume (`suspend.rs`, `golden.rs`, docs): check the golden base, build memory as a reflink or sparse copy of the golden memory with the diff written in, fall back when the base is gone; docs. SU-R29, R30.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| A | SU-3.1 | hermetic + unit tests R26-R28 | vam | Sonnet high (VM lifecycle) | 90 min | SU2 PR2 merged | [x] | #448 |
| B | SU-3.2 | tests R29; docs R30; existing suspend scenarios stay green | vam | Sonnet high (VM lifecycle) | 90 min | A | [x] | #449 |

CI lines: A `CI: tests=vam-orchestrator`; B `CI: scenarios=a-parked-run-resumes-on-its-own-machine lane=yes`.

SU3 VERIFIED 2026-12-11 (#448, #449). A re-bake reuses the golden key, so `diff_base` binds the golden memory file's identity (`key@size-mtime`), read before the load.

**Later, tracked:** decrypt on page fault (UFFD), diff chains across several suspends.

### Phase SU4 — Warm pool

**Goal:** spec `spec/features/runtime-suspend/4-warm-pool.md` (SU-R31..R36), behind `VAMD_WARM_POOL` (default 0, off).
**Depends on:** SU3 built.
**Plan:** approved 2026-12-11 06:27Z (coordinator for the owner, harness drive; two PRs).
**Exit:** every SU-R met; the new scenario active (advisory `firecracker` job green); spec `verified`.

**Items** (each cites the requirements it delivers)

- [x] `SU-4.1` pool fill and drain (`manager.rs`, new `warm_pool.rs`, `golden.rs`): the setting; pooled VMs spawned, staged and loaded paused under pre-made session ids with their own slots and golden leases; drain on key change, lower N, shutdown and full node; kill leftovers at start. SU-R31, R34.
- [x] `SU-4.2` claim (`api/run_start.rs`, `manager.rs`): atomic take, patch drive, resume, reseed, boot path `warm-pool`, refill; fall back under the same id; dirty-page tracking and identity check with suspend on; docs. SU-R32, R33, R35, R36.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Depends on | Status | PR |
|---|---|---|---|---|---|---|---|---|
| A | SU-4.1 | hermetic tests R31, R34 | vam | Sonnet high (VM lifecycle) | 90 min | SU3 PR B merged | [x] | #450 |
| B | SU-4.2 | `a-run-starts-on-a-warm-pool-vm`; hermetic tests R32, R33, R35; docs R36 | vam | Sonnet high (VM lifecycle) | 90 min | A | [x] | #451 |

CI lines: A `CI: tests=vam-orchestrator`; B `CI: scenarios=a-run-starts-on-a-warm-pool-vm,two-sessions-restore-from-the-golden-snapshot-at-once lane=yes`.

SU4 VERIFIED 2026-12-11 (#450, #451). MicroVM lessons: an adopted handle must attach before a drive patch, and a claim links the session's vsock listeners into the pooled VM's jail (they are bound after the pool loaded it).

LANE COMPLETE: SU1-SU4 verified; next is the one release PR to main. Deploy note: rebuild the guest image (vam-runtime changed in SU1); new settings VAMD_SUSPEND, VAMD_SUSPEND_TTL_SECS, VAMD_SUSPEND_MAX_BYTES, VAMD_SUSPEND_BETWEEN_RUNS, VAMD_WARM_POOL, all off by default.

**Later, tracked:** pools for other sizes and images; claims by follow-ups, App runs and resumes; automatic pool sizing.
