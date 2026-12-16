# vam-slots: several vamd on one host, safely

Status: **approved by the owner 2026-12-16** (decision card: Q1, Q2 and Q3 as recommended).
Read against `main` at `a192daa`. Lane branch: `feat/vam-slots`. Tracker:
`.cursor/workstreams/vam-slots.md`. Part of the Squrell Cloud M1 scope (approved 2026-12-15),
which places several customer `vamd` instances ("slots") on one shared EC2 host, run by the Nexus
agent. Page version: https://claude.ai/artifact/TYWxb8F5e5t6GtUQZ2comL

## 1. What it solves

`vamd` assumes it owns the whole host. On a shared host two vamd kill each other's VMs at start,
share one jail folder, and see each other on loopback, so one customer's restart, crash or load
hurts another. This lane makes each vamd a well-behaved slot: it touches only its own VMs, folders,
cgroup and network, starts only in a safe `cloud-slot` profile, and knows the real client IP behind
the edge.

Split of work: **VAM (this lane)** adds settings and checks inside vamd and the app. **The Nexus
agent** (Squrell Cloud lane `nexus-core`) creates the slot: folders, filesystem, network namespace,
firewall, systemd unit and slice, then sets those settings. The line between them is the **slot
profile** (section 4).

One stock vamd per host works today, so the agent can be built against stock VAM while this lane
lands. Only a second slot on a host needs VS1.

## 2. How it works

```mermaid
flowchart TB
 subgraph HOST[EC2 host, nested virt]
  AG[Nexus agent, root] -->|writes| U[systemd unit + slice per slot]
  subgraph A[Slot A: own netns, mount ns, PID ns, filesystem]
   VA[vamd A, profile cloud-slot] -->|jailer --parent-cgroup --netns --resource-limit| FA[Firecracker VMs, base /srv/slots/A/jail]
   TA[telemetry: off or unix socket]
  end
  subgraph B[Slot B: same shape]
   VB[vamd B] --> FB[VMs, base /srv/slots/B/jail]
  end
  U --> VA
  U --> VB
  NFT[nft: drop jail uids and slot netns to IMDS, RFC1918, CGNAT, host addrs, other slots]
 end
 EDGE[Pingora edge] -->|TLS pinned to slot ca.pem, X-Forwarded-For from CF-Connecting-IP| VA
 VA -->|trusted proxy list| RL[login rate limit and audit per real client]
 VA -.->|on start: kill only VMs under own jail base| FA
```

```mermaid
sequenceDiagram
 participant M as Nexus master
 participant AG as Agent
 participant V as vamd (slot)
 M->>AG: create slot (allocation record)
 AG->>AG: derive paths, ports, uid, cgroup from record
 AG->>AG: make filesystem, netns + veth, nft rules, unit + slice
 Note over AG: any step fails: slot does not start
 AG->>V: one-shot vamd --init --bootstrap-admin (email, generated password)
 V->>V: create org_admin with must_change_password = true
 AG->>V: start unit (VAMD_PROFILE=cloud-slot)
 V->>V: preflight checks profile, refuses unsafe settings
 V->>V: reconcile: adopt or kill only own VMs
 V-->>AG: GET /v1/health ok
 AG->>AG: read slot ca.pem, compute pin
 AG->>M: report running + pin + encrypted first password
```

```mermaid
stateDiagram-v2
 [*] --> MustChange: bootstrap-admin creates user
 MustChange --> MustChange: other calls get 403 password_change_required
 MustChange --> Active: POST /v1/me/password succeeds
```

## 3. Data

| Where | Field | Type | Written by |
|---|---|---|---|
| users table | `must_change_password` | bool, default false | bootstrap-admin sets true; `POST /v1/me/password` clears it |
| vamd environment | slot profile settings (section 4) | env, read at start | Nexus agent only, from the allocation record |

No new tables. Bootstrap values go only to the one-shot init run, never to the long-running unit.

## 4. Interfaces

### Slot profile settings

| Setting | Value | Effect | Phase |
|---|---|---|---|
| `VAMD_JAIL_BASE` | absolute path, default `/srv/jailer` | Jail base for this vamd; start sweep and reaper look only here | VS1 |
| `VAMD_RUN_DIR` | path in the slot filesystem | Firecracker sockets and logs; no `/tmp` fallback in the cloud profile | VS1 |
| `VAMD_JAILER_PARENT_CGROUP` | cgroup of the slot slice | Passed as `--parent-cgroup`, so the slot memory cap covers its VMs | VS2 |
| `VAMD_JAILER_NETNS` | path to the slot netns | Passed as `--netns` | VS2 |
| `VAMD_JAILER_RLIMITS` | `fsize=…,no-file=…` | Passed as `--resource-limit` | VS2 |
| `VAMD_TELEMETRY_LISTEN` | adds `off` and `unix:/path` | No plaintext TCP telemetry on a shared host | VS2 |
| `VAMD_SESSION_CAP` | integer, default 64 | Node-wide cap on live VMs on every admission path; over cap `429 capacity` | VS3 |
| `VAMD_TRUSTED_PROXIES` | CIDR list, default empty | Only from these peers is the last `X-Forwarded-For` hop the client IP (login limit, audit) | VS4 |
| `VAMD_PROFILE` | `cloud-slot` or unset | Preflight that fails closed (below) | VS6 |

`VAMD_PROFILE=cloud-slot` exits non-zero, naming the setting, when: the jailer is off; insecure dev
or process mode is on; a test-seam env is set; rate limits are off; `HTTP(S)_PROXY` is set; jail
base, run dir, parent cgroup or netns is missing; telemetry is on TCP outside loopback; trusted
proxies is empty; or a data path is outside the slot root.

### API

| Route | Change | Errors |
|---|---|---|
| `POST /v1/auth/login` | Adds `password_change_required: true` for a flagged user | none new |
| other `/v1/*` for a flagged user | Refused except `GET /v1/me`, logout, `POST /v1/me/password` | `403 password_change_required` |
| `POST /v1/me/password` | Also clears the flag | existing |
| `GET /v1/node` | Real `session_cap` and live count; `profile` field | none new |

The MCP, HTTP-adapter and OAuth-refresh fetches use the strict address classifier (VS4, review
finding F5): CGNAT, NAT64 and the host's own addresses are refused, as the base guard already does.

### App (Squrell-App)

On `password_change_required` the app shows only a "Set your password" screen, then continues.

## 5. Permissions and safety

- Only the agent (root, operator) sets the profile. No API changes these settings.
- The reaper kills a process only if its `/proc/<pid>/root` is under its own jail base.
- A header client IP is trusted only when the TCP peer is in `VAMD_TRUSTED_PROXIES`.
- The first password is never in the long-running unit's environment or logs.
- Disk is capped by a quota on the slot filesystem, set by the agent (no VAM disk budget in M1).
- Honest limit: vamd stays root with `CAP_SYS_ADMIN` for the jailer. This is hardening against bugs
  and neighbour mix-ups, not containment of a compromised vamd; only invite-only Free orgs go on
  shared hosts in M1.

## 6. Failure paths

| Event | What happens |
|---|---|
| Slot A restarts, crashes or upgrades | A adopts or kills only its own VMs; B is untouched (neighbour test, 20 rounds) |
| Profile check fails | vamd exits non-zero naming the setting; the agent reports the slot failed |
| Agent fails to load netns, cgroup or firewall | The unit is not started |
| Slot hits its memory cap | The kernel acts inside that slot's slice only |
| Session cap reached | `429 capacity` in that slot only |
| vamd regenerates its certificate | The agent re-reads `ca.pem` after each start and reports the new pin |
| Host reboot | Each slot sweeps only its own jail base and recovers its own sessions |
| First password lost before change | M1: delete and recreate the Free org; operator reset is next scope |

## 7. What it changes

| Piece | Change | Kind |
|---|---|---|
| Startup reaper (`reconcile.rs` `scan_proc_for_firecracker_pids`, kill loop) | Own jail base only | deviates |
| Jail base (`vam-core/src/jail.rs` `DEFAULT_CHROOT_BASE`), start sweep (`bin/vamd.rs`) | Configurable; own base only | extends |
| Jailer launch (`vam-core/src/vmm.rs`) | Parent cgroup, netns, rlimits (already in `vam-firecracker/src/jailer.rs`) | extends |
| Telemetry listener (`daemon.rs`) | Off and unix socket | extends |
| Session cap (`golden_queue.rs` `SESSION_CAP`, App sessions only) | Setting on every admission path | extends |
| Rate limit (`api/rate_limit.rs`, ignores `X-Forwarded-For`) | Trusted proxy list | extends |
| Bootstrap admin (`password.rs`), `POST /v1/me/password` | Must-change flag | extends |
| Install and upgrade on cloud hosts | The agent writes its own unit from the slot profile; `vam node install` and `vam upgrade` are not used there (owner, Q1) | deviates, approved |
| Jail uid | One jail uid per slot (`VAMD_JAILER_UID`); a uid per VM is later (owner, Q2) | builds on |
| Strict address classifier (F5) | Added to VS4 (owner, Q3) | extends |

## 8. Phases

| Phase | Outcome | Size | Depends on |
|---|---|---|---|
| VS1 Neighbour safety | Own jail base and run dir, reaper limited to own VMs, no `/tmp`; two slots survive 20 restart, crash and upgrade rounds of each other | M | the M1 spike |
| VS2 Jailer containment | Parent cgroup, netns, rlimits; telemetry off or unix socket | M | VS1 |
| VS3 Capacity | Node-wide session cap on every admission path; real numbers on `GET /v1/node` | S | none |
| VS4 Behind the edge | Trusted proxy list, real client IP in limit and audit, strict address classifier | S | none |
| VS5 First password | Must-change flag in vamd and the set-password screen in the app | S | none |
| VS6 Cloud-slot profile | `VAMD_PROFILE=cloud-slot` preflight that fails closed, plus the slot profile doc | S | VS1 to VS4 |

## 9. Decisions

1. The agent writes its own systemd unit; the installer is not used on cloud hosts. (Q1, approved)
2. One jail uid per slot in M1. (Q2, approved)
3. The strict address classifier (F5) is in VS4. (Q3, approved)
4. Disk is capped by a per-slot filesystem quota from the agent. (Q4, recommended)
5. The set-password screen in Squrell-App ships in VS5. (Q6, recommended)
6. Lane owner on the VAM side: **open** (Q5).
