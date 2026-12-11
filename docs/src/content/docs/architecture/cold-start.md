---
title: Cold start and the golden snapshot
description: How a new session gets a running microVM, what is measured, and what is not built.
status: shipped
proves:
  - vm-restores-from-the-golden-snapshot
  - two-sessions-restore-from-the-golden-snapshot-at-once
  - a-run-starts-on-a-warm-pool-vm
  - crates/vam-orchestrator/src/golden.rs::bake_waits_for_the_real_guest
---

A session needs a running microVM. VAM gets one of two ways. On a node with snapshot restore on
(the default), it restores a **golden snapshot** baked at startup. Otherwise, or when a restore is
not possible, it boots cold.

The scenario `vm-restores-from-the-golden-snapshot` shows the restore path on the microVM lane: two
sessions in a row both emit `session.booted` with `data.bootPath: restore`, and the second run
succeeds. Process mode has no snapshots (`process_mode.rs`: snapshots off), so this page is about
the microVM node only.

## Bake

At startup the node boots one VM with the node's kernel and rootfs (2 vCPU, 512 MiB:
`GOLDEN_VCPU`, `GOLDEN_MEM_MIB`, `golden.rs:15-16`), waits until the real guest has registered and
says it is ready, pauses it and writes the snapshot (`bake_into`, `golden.rs:828`; the unit test
`bake_waits_for_the_real_guest` and `bake_does_not_snapshot_a_guest_that_never_becomes_ready` cover
the wait). The files live under `<drive9 root>/golden/<key>/`:

| File | What it is |
|---|---|
| `vm_state.bin`, `vm_mem.bin` | Firecracker's VM state and memory |
| `disk.ext4` | The empty 1 GiB ext4 data drive the bake booted against (`GOLDEN_DISK_BYTES`) |
| `key.json` | The key and what it was made from |

The node bakes before its API answers.

## The key

`compute_golden_key` (`golden.rs:263`) hashes the kernel, the rootfs, the root-drive layout tag
(`ROOT_DRIVE_LAYOUT`), the vCPU count and the memory size. Change the kernel or rootfs and the key
changes, so an old snapshot is never restored against a new image. A jailed node mixes in a
`jailed-flat-v1` tag: a jailed snapshot records in-jail file names and cannot restore on an unjailed
node, nor the reverse.

Hashing the kernel and rootfs on every start is slow, so the hashes are cached per file, keyed by
size and modification time. A file changed within the last two seconds is never cached
(`HashCache`, `golden.rs:195-245`).

## Restore

`resolve_restore_candidate` (`golden.rs:444`) decides for each new session. It returns a restore
candidate, or the reason to boot cold (`ColdBootReason`, `golden.rs:378`):

- `VAM_SNAPSHOT_RESTORE=0` (restore disabled);
- a storage profile other than `default`;
- the session image is missing, empty or larger than 1 GiB;
- no complete snapshot for the current key;
- on a jailed node, golden files the jailed VMM could write (`check_golden_files_for_jail`: the memory
  and state files must be readable and not writable by the jail uid).

On restore, Firecracker loads the snapshot, the session's own image replaces the data drive and the
guest remounts it (`image_fits_golden_disk`, `golden.rs:426`).

Many sessions can restore at the same time. Each session takes its own slot from the node's CID
allocator, golden or cold, and `sessions.guest_cid` records that slot. A restored guest keeps the
guest CID baked into the snapshot (3) inside its VM; the host never reaches a guest by CID, because
each VM's vsock is its own Unix socket and the restore loads onto the session's socket
(`vsock_override`). Before RR1 a restore reserved the baked CID itself, so a second session started
while one was running booted cold. The scenario `two-sessions-restore-from-the-golden-snapshot-at-once`
starts a second session while the first is still running; both report `data.bootPath: restore`.

## What was measured

| Figure | What it measured | Source |
|---|---|---|
| About 225 ms | Session start with golden restore, median of 15, on the CI lane | CI microVM lane, measured 2026-10-24 |
| About 60 to 120 ms | The VM itself becoming ready, same runs | same line |

These are lane figures, on shared CI hardware, and one measurement day. They are not a promise. The
50 ms target for session start is not met. The node also prints the time its golden key took and
whether the hashes were cached (`[orchestrator] golden key: <n>ms cached=<bool>`,
`golden.rs:461-466`), and with `VAM_TIMING=1` the node logs the phases of a start (`timing.rs:1`).

## A parked run's own snapshot

With `VAMD_SUSPEND=1`, a decision on a parked run tries the run's own snapshot before the golden one: the
session emits `session.booted` with `data.bootPath: suspended`. When that snapshot cannot be used, the boot
is exactly the one on this page, golden restore or cold. See
[Playbooks, gates and approvals](/runtime/workflow/#suspend-at-park).

## The warm pool

About 100 ms of a golden restore is spawning the VMM, staging the files and loading the snapshot, and none
of it depends on the run. With `VAMD_WARM_POOL=N` (N above 0, off by default), a node keeps up to N VMs
that have done exactly that, so a new run only has to patch in its own workspace drive, resume and reseed.

A pooled VM is loaded from the default golden snapshot and left **paused**. It has no workspace drive
patched in, no identity and no reseed: nothing of a run is in it. It costs RAM, the guest memory it maps,
and a slot of the node's CID allocator, each. The pool fills when vamd starts and on the minute tick, and
gives its VMs up first: a session that finds the node full takes a pooled VM's slot, the pool stops
refilling for a few minutes, and a new golden snapshot, a lower N or a shutdown drains it. A VM an earlier
vamd left behind is stopped at start. A pooled VM is only counted as stopped once its exit is confirmed: one
still there after its shutdown, or whose process start time cannot be read, keeps its CID slot (reserved at
start before any session is admitted) and its record in `warm-pool.json` until a later start confirms it.

A run started through `POST /v1/runs` on the node's default image and size takes one pooled VM and uses its
session id. The session emits `session.booted` with `data.bootPath: warm-pool`, and one replacement is
filled in the background. The scenario `a-run-starts-on-a-warm-pool-vm` shows it. When the claim fails (the
drive patch, the resume or the reseed), the pooled VM is stopped and the same session boots as it would
without a pool, golden restore or cold; the run does not fail. Follow-ups, App runs and resumes do not
claim a pooled VM.

## Not built

- No demand-paged memory (UFFD): `vam-core` and `vamd` never set a UFFD memory backend (the vendored Firecracker client has the type; nothing uses it).
- No pool for images or sizes other than the node's default, and no automatic pool size: the pool is `VAMD_WARM_POOL` VMs of the default snapshot, for new runs only.
- No suspend by default: a parked run keeps no snapshot unless the node sets `VAMD_SUSPEND=1`, and a run whose snapshot cannot be used boots as above.
