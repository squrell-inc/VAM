---
feature: vam-slots
code: VS (VS1 uses VS-R1 to R9)
lane: feat/vam-slots
phase: VS1
title: Neighbour safety
status: approved
approved_by: Roshan (decision card, 2026-12-16 08:22Z: "Approve as drafted")
approved_at: 2026-12-16
design: design/vam-slots.md (section 4 VAMD_JAIL_BASE and VAMD_RUN_DIR rows, 5, 6, 8 row VS1)
scope: https://claude.ai/artifact/VKh9WK3xUrFS9iFE2qYap8 (Squrell Cloud M1)
tracker: .cursor/workstreams/vam-slots.md
depends_on: the Squrell Cloud M1 spike (two stock vamd on one R8i host reproduce the neighbour kill)
new_routes: []
changed_routes: []
new_protocol: []
locked_decisions_relied_on:
  - Several vamd per host in M1 (Squrell Cloud scope, 2026-12-14).
  - The Nexus agent writes each slot's systemd unit and gives each slot its own jail base, run dir and jail uid (design Q1, Q2, 2026-12-16).
  - A node with none of the new settings behaves exactly as today (self-hosted installs).
---

# VS1: Neighbour safety

## Intent

Two vamd on one host today kill each other's Firecracker VMs at start (`reconcile.rs` reaps every
`firecracker` or `jailer` process it did not adopt) and share `/srv/jailer` and `/tmp`. After VS1,
each vamd works only inside its own jail base and run dir, so restarting, crashing or upgrading one
slot does not touch another slot's VMs or files.

Ownership is decided by where a process is jailed: a running Firecracker's root is
`<base>/firecracker/<id>/root` (`vam-core/src/jail.rs`). A `jailer` still in setup has root `/` and is
therefore never counted as anyone's. All of VS1 applies only to a jailed node (`jailed_node` in
`bin/vamd.rs`); a `--no-jailer` or process-mode node keeps today's behaviour.

## Out of scope

- Parent cgroup, network namespace and resource limits for the jailer; telemetry (VS2).
- The session cap (VS3), trusted proxies (VS4), the first password (VS5), the `cloud-slot` preflight (VS6).
- Creating units, filesystems or namespaces for a slot (Nexus agent).
- Any route, table or proto field.
- `/tmp` use by process mode (`process_vmm.rs`), which never runs on a cloud host.

## Requirements

**VS-R1** WHEN vamd starts THE SYSTEM SHALL read `VAMD_JAIL_BASE`, resolve it to its canonical path, and use that path as the jail base of every VM it starts and of its start sweep and reaper; it SHALL exit 1 with a message naming `VAMD_JAIL_BASE` when the value is not absolute or cannot be resolved; when unset the base stays `/srv/jailer`.
Proves: Unproven (unit tests on a pure resolver in `daemon.rs` that maps the environment to the jail base and run dir: `jail_base_from_env_is_canonical`, `relative_jail_base_is_refused`, `unresolvable_jail_base_is_refused`, `jail_base_defaults_to_srv_jailer`)
Status: pending

**VS-R2** WHEN `VAMD_RUN_DIR` is set on a jailed node THE SYSTEM SHALL use it as the run dir for the vsock sockets and for each VM's Firecracker API socket and jailer stdout and stderr files (today `/tmp/vam-fc-<id>.socket`, `.stdout`, `.stderr` in `vmm.rs`), and SHALL create no `/tmp/vam-*` entry for a jailed VM; when unset the vsock run dir stays `<jail base>/run` and the other files stay where they are today.
Proves: Unproven (unit tests: the resolver test `run_dir_from_env`; in `vmm.rs` `jailed_vm_paths_live_under_the_run_dir`, which builds a VM's socket and log paths from a given run dir and asserts none starts with `/tmp`)
Status: pending

**VS-R3** WHEN `VAMD_RUN_DIR` is set on a node that is not jailed THE SYSTEM SHALL ignore it and log one `warn` event naming it.
Proves: Unproven (resolver unit test `run_dir_ignored_without_jailer`)
Status: pending

**VS-R4** WHEN `VAMD_RUN_DIR` is set and is not on the same filesystem as the jail base THE SYSTEM SHALL exit 1 at start with the existing different-filesystem preflight error, whose label for the run dir names `VAMD_RUN_DIR`.
Proves: Unproven (unit test in `vam-core/src/jail.rs` preflight: `run_dir_label_names_the_setting`)
Status: pending

**VS-R5** WHEN startup reconciliation runs on a jailed node THE SYSTEM SHALL count as its own only a `firecracker` or `jailer` process whose `/proc/<pid>/root` equals or is under its canonical jail base followed by a path separator, and SHALL leave every other process unsignalled and log one `info` event with the count of ignored processes; on a node that is not jailed reconciliation is unchanged.
Proves: Unproven (unit tests in `reconcile.rs`, where the scan takes the jail base and an injected root lookup and reconciliation takes the base as a parameter: `a_process_under_another_base_is_not_ours`, `a_sibling_prefix_base_is_not_ours` for `/srv/slots/a` vs `/srv/slots/ab`, `a_jailer_in_setup_is_not_ours`, `only_own_orphans_are_killed`, `unjailed_node_reaps_as_before`)
Status: pending

**VS-R6** WHEN a process's root cannot be read (it ended, or permission is refused) THE SYSTEM SHALL treat it as not its own.
Proves: Unproven (unit test in `reconcile.rs`: `unreadable_root_is_not_ours`)
Status: pending

**VS-R7** WHEN a jailed vamd sweeps stale jails at start or removes a VM's jail artifacts THE SYSTEM SHALL look only under its own jail base and pass only its own run dir as a link dir (today `bin/vamd.rs` and `remove_jail_artifacts` in `vmm.rs` also pass `std::env::temp_dir()`).
Proves: Unproven (unit tests in `vam-core/src/jail.rs`: `sweep_stays_in_own_base_and_run_dir`; in `vmm.rs`: `remove_jail_artifacts_skips_tmp_when_run_dir_is_set`)
Status: pending

**VS-R8** WHEN two jailed vamd with different jail bases, run dirs and jail uids run on one KVM host with sessions open in both, and slot A is restarted, killed with `SIGKILL` and restarted, and upgraded (binary swapped, unit restarted), 20 rounds in all, THE SYSTEM SHALL keep every session of slot B running and answering, and slot A SHALL recover its own sessions as it does today.
Proves: Unproven (host check `scripts/slots/neighbour-check.sh`, run on the M1 spike host before the lane's release; it needs KVM and root, so it is not part of CI)
Status: pending

**VS-R9** WHEN neither `VAMD_JAIL_BASE` nor `VAMD_RUN_DIR` is set THE SYSTEM SHALL behave as before VS1 on a single-vamd node.
Proves: the existing scenario suite and `cargo test --workspace` stay green with no scenario `then` changed
Status: pending

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
