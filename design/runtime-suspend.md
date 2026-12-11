# Design: suspend and resume

Harness lane 13, branch `feat/runtime-suspend`, spec code **SU**. Status: approved 2026-12-10 (coordinator, under the harness drive): suspend first, warm pool last.

## 1. What it solves

When a run waits on a person (an approval or a question), VAM keeps its VM warm for 5 minutes, then shuts it down. The answer later boots a fresh VM, so everything the agent had running or loaded in memory is lost and redone. This lane saves the parked VM to disk instead and brings it back, memory and all, when the run wakes.

Sources: the approved plan (lane 13, choice H3) https://claude.ai/artifact/JHbG1kZJSV82eBqbjAKH1Q, its scope https://claude.ai/artifact/UtYHfvBmGKd7cHVz2D9amw, research `resourceful-harness/research/4-runtime-vm.md`. Builds on lane 6, concurrent restores (`design/runtime-restores.md`, on `feat/runtime-restores`, not yet on main).

**First cut (SU1), simplest:** only the park path that exists today (approval or question, after keep-warm), one full snapshot, encrypted, behind an operator switch that is off by default. Every failure falls back to today's fresh-VM resume, so nothing can get worse.

## 2. How it works

### Today (main)

```mermaid
flowchart LR
  A[Run asks for approval] --> B[Run PAUSED, VM kept warm 300 s]
  B -->|decision in time| C[Same VM carries on]
  B -->|window ends| D[sweep_keep_warm: shut VM down, commit workspace, reserve workspace]
  D --> E[Decision arrives]
  E --> F[New VM from golden snapshot + workspace]
  F --> G[Run resumes from host checkpoint; processes and RAM lost]
```

### After SU1

```mermaid
flowchart TD
  A[Keep-warm window ends] --> S{VAMD_SUSPEND on, microVM node, nothing blocks it?}
  S -->|no| T[Today's park: shut down]
  S -->|yes| P[Pause VM]
  P --> W[Full snapshot: vm_state + memory]
  W --> K[Keep the session's disk image as is; encrypt memory, state and disk]
  K --> X[Kill VMM, free RAM and slot; settle workspace at last turn commit; reserve workspace]
  X --> R[(run_suspend row: state SUSPENDED)]
  R --> D[Decision arrives]
  D --> C{Snapshot usable? same key, same workspace HEAD, files intact, not expired}
  C -->|no| O[Delete snapshot, today's fresh-VM resume]
  C -->|yes| L[Decrypt, take a free slot, load snapshot with new vsock path]
  L --> U[Resume VM, host reseeds the guest as for a golden restore]
  U --> Q[Host sends the same resume task as today]
  Q --> Z[Run carries on with its processes and memory; snapshot deleted]
```

### Resume exchange

```mermaid
sequenceDiagram
  participant App
  participant vamd
  participant VM as Guest (vam-runtime)
  App->>vamd: decision (approve / answer)
  vamd->>vamd: check run_suspend row, key, HEAD, expiry
  vamd->>vamd: decrypt memory, state and disk files, allocate slot, new session row
  vamd->>VM: LoadSnapshot (vsock_override, same disk image) + Resume
  VM->>VM: transport reset seen: drop in-flight task
  vamd->>VM: reseed (as after a golden restore)
  vamd->>VM: ExecuteTask (resume from host checkpoint, as today)
  VM-->>vamd: turns continue
  vamd->>App: run events, session.booted bootPath "suspended"
```

### Snapshot states

```mermaid
stateDiagram-v2
  [*] --> Writing: keep-warm ends
  Writing --> Suspended: files written and encrypted
  Writing --> [*]: write fails (fall back to today's park)
  Suspended --> Resuming: decision arrives
  Resuming --> [*]: resumed (files deleted)
  Resuming --> [*]: load fails (files deleted, fresh-VM resume)
  Suspended --> [*]: run ends, deleted, Space erased, forget, expiry, node key change
```

## 3. Data

| Item | Type | Written by | Notes |
|---|---|---|---|
| Table `run_suspend` | one row per suspended run | vamd | Deleted with the files |
| `run_id` | TEXT PK | vamd | The parked run |
| `state` | TEXT `WRITING` / `SUSPENDED` / `RESUMING` | vamd | A `WRITING` or `RESUMING` row found at start is cleaned up |
| `golden_key` | TEXT | vamd | Kernel, rootfs, VMM and size hash; must match to load |
| `workspace_head` | TEXT | vamd | HEAD committed at park; must match at resume |
| `vm_size` | TEXT (vcpu, mem MiB) | vamd | From the run's session |
| `dir` | TEXT | vamd | `<drive9 root>/suspend/<run hash>/` |
| `bytes` | INTEGER | vamd | For the node cap |
| `expires_at` | INTEGER unix | vamd | Park time + `VAMD_SUSPEND_TTL_SECS` (default 24 h), never later than the workspace reservation |
| `created_at` | INTEGER | vamd | |
| Files in `dir` | `vm_state.bin.enc`, `vm_mem.bin.enc`, `disk.ext4.enc` | vamd | All three sealed (security review F5, SU-R16); each AES-256-GCM, chunked, with a per-file key derived from the node's secrets master key, the run hash, a random salt and the role. `disk.ext4.enc` seals the session's own image, kept unchanged so the guest page cache stays true |

No new fields on existing tables. `sessions` gets nothing new; the resumed VM is a new session row, as a resume is today.

## 4. Interfaces

**No new API routes, no new built-in tools, no new guest messages.**

| Item | Change |
|---|---|
| `session.booted` event | `data.bootPath` gains the value `suspended` (today `restore` or `cold`) |
| Run receipt | One line: `resumed from suspend` with snapshot age, or `suspend fell back: <reason>` |
| Operator settings | `VAMD_SUSPEND` (0/1, default 0), `VAMD_SUSPEND_TTL_SECS` (default 86400), `VAMD_SUSPEND_MAX_BYTES` (node cap, default 20 GiB) |
| Guest (vam-runtime) | After a run-snapshot restore the host reseeds the guest as after a golden restore; the guest drops the task whose transport died. Same messages as today. A guest image rebuild only if the guest needs a change for this |

## 5. Permissions and safety

- Nobody calls suspend; vamd decides. No person or agent can read, list or download a snapshot.
- Snapshots hold whatever was in guest RAM, so they are user data at rest: memory, state and disk files encrypted with the file's role bound in (SU-R16), folder readable only by vamd, never inside a jail the VM can write.
- Deleted when: the run reaches any end state, the run is deleted, its Space is erased, the agent is revoked or deleted, the person uses memory "forget" or erase (all snapshots of that person's runs go), expiry, or the node key or golden key changes. The sweep that removes abandoned run rows also removes orphan folders.
- Off by default until the memory erase hook (M12) exists, then on by default (choice H3, note N9).
- Limits: one snapshot per run; node cap `VAMD_SUSPEND_MAX_BYTES`; when full, the run parks the old way.
- Not suspended (parks the old way): process mode, a run with a background process or worker running (rule from `design/long-work.md`), App sessions, a storage profile other than `default`.
- Receipt shows whether a resume came from a snapshot and its age.

## 6. Failure paths

| Case | What happens |
|---|---|
| vamd crashes while writing | `WRITING` row found at start: delete files; run stays parked, resumes the old way |
| vamd crashes while resuming | `RESUMING` row found at start: delete files; existing crash resume takes the run |
| Snapshot will not load (new kernel, VMM, CPU, corrupt, key changed) | Delete; fresh-VM resume as today; receipt says why |
| Workspace HEAD moved since park | Delete; fresh-VM resume (the reserved workspace should not move, so this is a guard) |
| Reseed does not complete within the boot timeout | Kill VM, delete snapshot, fresh-VM resume |
| Run stopped while suspended | Run ends `stopped`, snapshot deleted |
| Agent revoked or Space deleted | Snapshot deleted with the run; resume is refused as today |
| Disk full while writing | Write fails, partial files deleted, old park |
| Expired | Sweep deletes; a later decision resumes the old way |

## 7. What it changes in existing designs

| Item | Mark |
|---|---|
| Keep-warm park (`sweep_keep_warm`, `docs/runtime/workflow.md`) | **Extends**: adds a snapshot step before the VM goes down |
| Golden restore and lane 6 slot allocation | **Builds on**: a resume restores like golden, with its own files, taking a free slot |
| Crash resume and HITL checkpoint resume | **Builds on**: unchanged; the host still resumes from its own checkpoint |
| "One run, one VM, terminated at the end" (A11) | **Deviates**, already approved as H3 ("today's path as fall-back; encrypted; erase and forget drop snapshots; expiry no longer than the erase promise") |
| Memory erase hook M12 | **Builds on** when it lands; SU1 deletes snapshots on today's forget, run delete and Space erase paths directly |
| `design/agent-runtime.md` A11, `cold-start.md` "Not built" | **Extends**: docs updated |

No locked decision changes beyond the approved H3. No new route or protocol.

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| SU1 Suspend parked runs | A run parked on a person resumes its own VM with RAM and processes; off by default; falls back to today | M | Lane 6 RR1 on main |
| SU2 Suspend between runs | A follow-up message in the same thread resumes the last run's VM instead of a fresh one; on by default once M12 is in | M | SU1, M12 |
| SU3 Smaller, faster snapshots | Diff snapshots (dirty pages) and lazy memory loading, so park and resume cost less disk and time | M | SU1 |
| SU4 Warm pool | A few restored, paused golden VMs per size ready to claim; the run's brief and identity are given at lease time | S–M | Lane 6 |

Later, tracked: fork (restore one snapshot several times, "try two plans"); keep snapshots across upgrades; per-node `queued` state when full.

### SU2 amendment (2026-12-10)

- **Data:** `run_suspend` gains `kind` (`parked` / `between_runs`), `thread_ref`, `agent_id`, `workspace_id`, `person_id`; one `between_runs` row per thread. A between-runs row outlives its run; it goes on thread or agent delete, Space erase, forget, expiry, node cap.
- **Run end:** pause, compare the paused image's manifest with the newest complete turn commit; equal means nothing is unflushed, so snapshot, kill and settle as a normal end. Different means resume and end as today.
- **Next run:** a third restore source beside golden and cold, claimed atomically; reseed gives the new identity; the new run's task is sent.
- **Switch:** `VAMD_SUSPEND_BETWEEN_RUNS`, off by default until the memory erase hook (M12).

## 9. Questions

1. **Order: suspend first, warm pool last?** The plan listed warm pool first. Recommended: yes, suspend first, because golden restore already takes about 225 ms and the warm pool saves only about 100 ms, while suspend is what keeps memory. *Needs an answer.*
2. **Off by default in SU1?** Recommended: yes, operator switch; on by default only after M12, as the plan says.
3. **Snapshot lifetime?** Recommended: 24 hours, never past the workspace reservation; after that the run resumes the old way.
4. **Encrypt the memory file?** Recommended: yes (H3 requires it), with a key derived from the node's secrets master key. It costs about a second per GiB at park and resume; SU3 can make it cheaper.
5. **Branch name?** The scope says `feat/runtime-suspend`; recommended: use that.

## 10. Please confirm

Please confirm this design and the phase list so I can commit it to `feat/runtime-suspend` and start the SU1 spec.
