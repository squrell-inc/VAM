---
feature: tool-call binding
code: TC
lane: tool-call-binding (one fix PR to main)
phase: TC2
title: Guest hardening: no host link for commands, a real reseed after restore
status: approved
approved_by: Roshan, 2026-12-10 ("go" on the harness review page)
design: harness review, 2026-12-10
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - The guest is untrusted (AGENTS.md section 1); the runtime is the only guest process that speaks to the host.
  - Runtime restores RR-R1: many guests may be restored from one golden image at the same time.
---

# TC2: Guest hardening

## Intent

Two changes inside the guest. A command the `run` tool starts can no longer open its own
`AF_VSOCK` connection to the host. A guest restored from a snapshot reseeds the kernel's random
generator at once, so two guests restored from one image do not share random values.

## Out of scope

- Changing what network a command has: the egress proxy socket and TCP stay as they are.
- A `run` on a kernel without Landlock still runs (unchanged).
- VMGenID. The reseed uses the two ioctls and needs no VMM change.

## Requirements

**TC-R6** WHEN the `run` tool starts a command on a kernel with seccomp THE SYSTEM SHALL load a
filter, before dropping to the guest uid, under which `socket(AF_VSOCK, ...)` and the `io_uring`
calls fail with `EACCES` and every other call is allowed; a filter that cannot be loaded stops the
command.
Proves: Unproven (unit test: vam-runtime::seccomp::tests::host_link_filter_refuses_vsock_and_keeps_other_sockets)
Status: met

**TC-R7** WHEN a guest resumes from a snapshot THE SYSTEM SHALL credit the host's 256 bytes with
`RNDADDENTROPY` and reseed with `RNDRESEEDCRNG`; an error from either fails the resume, and the
host boots the session cold as it does for any failed reseed.
Proves: Unproven (unit test: vam-runtime::init::tests::rand_pool_info_layout; the ioctls need a real guest: check on a node with two restores of one image)
Status: met
