# Concurrent restores: several fast VM starts at once

Lane 6 of the Better VAM harness programme. Branch `feat/runtime-restores`. Spec code `RR`.
Scope: approved by Roshan 2026-12-10 01:34 IST (scope page "Better VAM harness: scope", lane 6,
size S). Research: project files `resourceful-harness/research/4-runtime-vm.md`. Read against
VAM main `6f0de04`.

## 1. What it solves

Only one session at a time can start from the golden snapshot (about 225 ms). A second session
that starts while the first is alive boots cold (seconds), silently. This lane lets every
session restore from the golden snapshot at the same time.

## 2. Why it happens (checked on main)

The snapshot was baked with guest CID 3 (`golden.rs:18`). Before a restore, vamd reserves CID 3
in the node's CID allocator (`manager.rs:1568-1584`). The allocator and the sessions table
(`idx_sessions_active_cid`, `session.rs:1175`) treat the CID as unique per node, so a second
restore finds CID 3 taken and boots cold.

The CID does not need to be unique on the host. Firecracker's vsock is a per-VM Unix socket, and
each restore is already loaded onto the session's own socket path with `vsock_override`
(`golden.rs:1292-1301`, `vmm.rs:1028`). Registration already accepts a guest that reports CID 3
when the host allocated a different value, because the instance id is the binding identity
(`vam-vsock/src/host.rs:237-252`). The host never talks to a guest by CID. So the CID is only a
bookkeeping key here: a per-session slot number that also feeds the network subnet index
(`manager.rs:1621`).

## 3. How it works

```mermaid
flowchart TD
  S["Session starts"] --> K{"Golden snapshot for this image and size?"}
  K -->|"no"| C1["Take a free slot from the allocator"] --> COLD["Cold boot with guest CID = slot"]
  K -->|"yes"| C2["Take a free slot from the allocator (same as cold)"]
  C2 --> R["Restore snapshot onto this session's own vsock socket (vsock_override)"]
  R --> G["Guest inside still says CID 3; host checks the instance id"]
  G --> RS["Reseed guest, mint session CA, start brokers"]
  RS --> RUN["Running, bootPath restore; row keeps the slot"]
  R -->|"restore or reseed fails"| COLD
```

Today vs after:

| | Today | After RR1 |
|---|---|---|
| Golden session's slot | Reserves baked CID 3 | Any free slot from the allocator |
| Second golden session at once | Cold boot | Restore |
| Guest's own CID | 3 | 3 (unchanged, it is in the snapshot) |
| Cold session | Free slot, guest CID = slot | Unchanged |
| Network subnet (TAP mode) | `slot - 3`, so golden always subnet 0 | `slot - 3`, unique per session |

## 4. Data

No new tables or fields. `sessions.guest_cid` keeps its name and unique index. Its meaning is
written down: the host's slot for the session. For a cold boot it equals the guest's CID; for a
golden restore the guest's CID is the baked one (3) and the row holds the slot. Written by
`record_vmm`, as today.

## 5. Interfaces

No new or changed routes, tools, events or CLI. `session.booted` keeps `data.bootPath`
(`restore` or `cold`). The log line "golden CID unavailable" goes away.

## 6. Permissions and safety

- Isolation is unchanged: each VM has its own jail, socket path, workspace drive and session CA.
- Two VMs restored from one snapshot share RNG state until reseed. Reseed already runs on every
  restore before brokers start (`manager.rs:1863`); a session whose reseed fails never runs on
  the restored VM (it boots cold). RR1 keeps that order and adds a test for it.
- Load: `GET /v1/node` advertises `maxSessions` (64), but ordinary session creation does not
  enforce it (only App sessions count and refuse). RR1 adds no new bound; restores are limited
  by host memory, as cold boots are. The memory file is mapped privately, so restores share
  unchanged pages. A real per-node limit with a `queued` state stays on the later list.
- Receipt: no change (boot path already recorded in the event).

## 7. Failure paths

- Restore or reseed fails: cold boot fallback, as today; the slot is kept for the cold boot.
- Allocator full: the start fails as a cold start does today (`CID allocation failed`).
- vamd restarts: reconcile re-reserves each live row's slot (`reconcile.rs:178-180`); no special
  case for golden rows any more.
- Golden files collected while a restore uses them: prevented by the existing lease count
  (`golden.rs:2417`), which already allows many holders.

## 8. What it changes in existing designs

| Item | Change |
|---|---|
| agent-runtime.md A16 "one golden-restored session at a time" | Fixed (builds on; it was a known gap, not a decision) |
| cold-start.md "what is not built" | Extends: concurrent restores now built |
| Golden snapshot and vsock_override restore | Builds on, no change |
| Registration CID check (instance id binds) | Builds on, no change |
| "One run, one VM" (H3) | Untouched; that is lane 13 |

No locked decision changes, no new route or protocol.

## 9. Phases

1. **RR1 Concurrent golden restores** (S): every session restores from the golden snapshot at
   the same time; slot taken from the allocator; hermetic test of two parallel restores; one
   new firecracker e2e scenario (mock replies, advisory CI job, no model cost); docs updated.
   Depends on nothing.

Later, tracked (not in this lane): restore time under load in the bench; a per-node `queued`
state when the node is full (agent-runtime V.5); warm pool, suspend and resume (lane 13).

## 10. Questions

1. Keep the column name `guest_cid` rather than rename to `slot`? Recommended: keep it and
   document the meaning (a rename is a migration for no user gain).
2. One phase or two? Recommended: one (size S); the KVM scenario ships in the same PR.
3. Add a node limit on restores running at the same time? Recommended: no, not in the first cut
   (a cold boot has no such limit either); the later `queued` state covers it; revisit if the
   bench shows contention.
