# Workstream: vam-slots

```yaml
status: active
slug: vam-slots
current_phase: VS1
design_docs:
  - design/vam-slots.md
```

## Goal

Several `vamd` run as isolated slots on one shared Squrell Cloud host: each touches only its own
VMs, folders, cgroup and network, starts only in the `cloud-slot` profile, sees the real client IP
behind the edge, and makes its bootstrap admin change the first password.

## Out of scope

- Creating slots (units, namespaces, firewall): the Nexus agent does that.
- A jail uid per VM, a VAM disk budget, operator password reset, `vam node install` slot support.

## Locked decisions

Do not re-litigate without editing this list.

1. Several vamd per host in M1 (Squrell Cloud scope, 2026-12-14).
2. The agent writes its own systemd unit from the slot profile (design Q1, 2026-12-16).
3. One jail uid per slot in M1 (design Q2, 2026-12-16).
4. The strict address classifier (F5) ships in VS4 (design Q3, 2026-12-16).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

| Phase | Name | Spec | Status |
|---|---|---|---|
| VS1 | Neighbour safety | `spec/features/vam-slots/1-neighbour-safety.md` (approved 2026-12-16) | [ ] |
| VS2 | Jailer containment | not drafted | [ ] |
| VS3 | Capacity | not drafted | [ ] |
| VS4 | Behind the edge | not drafted | [ ] |
| VS5 | First password | not drafted | [ ] |
| VS6 | Cloud-slot profile | not drafted | [ ] |
