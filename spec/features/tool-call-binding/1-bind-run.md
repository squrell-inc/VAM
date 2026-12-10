---
feature: tool-call binding
code: TC
lane: tool-call-binding (one fix PR to main)
phase: TC1
title: Bind a tool call to the session's run
status: approved
approved_by: Roshan, 2026-12-10 ("go" on the harness review page)
design: harness review, 2026-12-10
new_routes: []
changed_routes: []
locked_decisions_relied_on:
  - The guest is untrusted (AGENTS.md section 1): nothing the guest sends chooses whose rows a host tool reads.
  - Memory MS-R3: the conditions of a `personal` or `space` read are checked again from the host's rows, never from the call.
  - App switches AS-R29: a shared App with `memory: off` is offered no `space` kind.
---

# TC1: Bind a tool call to the session's run

Notes: line numbers are VAM `main` at `c55e4f7`.

## Intent

A tool call from a guest carries a lease with a run id. The checkpoint and inbox handlers already
check that this run is the run of the session the call arrived on. The tool-call path now makes
the same check at the port 52 dispatch, so every host tool reads the session's own run. Two
smaller checks move from the guest to the host's own rows.

## Out of scope

- A socket filter for `run` children and the snapshot reseed: phase TC2.
- A run with no stamped App switches still gets no switch gates (AS-R20 is unchanged).
- Any route, proto message or guest change. An honest guest already sends its own run.

## Requirements

**TC-R1** WHEN a guest sends `RequestToolAuthorization` with a lease that names a run other than
the latest run bound to the session the connection belongs to THE SYSTEM SHALL answer `Denied`
with a permission error and decide, record and reconcile nothing.
Proves: Unproven (unit test: vam-orchestrator::brokers::lease_run_tests::a_lease_for_another_sessions_run_is_refused)
Status: met

**TC-R2** WHEN a guest sends `ExecuteHostTool` with such a lease THE SYSTEM SHALL answer a
permission error and run no host tool. A session with no run refuses a lease that names any run;
a binding that cannot be read refuses; a lease that names no run is handled as before.
Proves: Unproven (unit test: vam-orchestrator::brokers::lease_run_tests::a_lease_for_another_sessions_run_is_refused)
Status: met

**TC-R3** WHEN vamd answers a `memory` call of kind `personal` or `space` THE SYSTEM SHALL refuse
it with `memory_kind_unavailable:` and dial no broker unless the run's host-written `memory_kinds`
input offers that kind.
Proves: Unproven (unit test: vam-orchestrator::memory_tool::tests::a_kind_the_run_was_not_offered_is_refused_by_the_host)
Status: met

**TC-R4** WHEN vamd answers a `memory` call of kind `pages` THE SYSTEM SHALL keep reading the
offer from the same input (HP-R23 unchanged).
Proves: Unproven (unit test: vam-orchestrator::memory_tool::tests::pages_answer_refuses_unoffered_runs)
Status: met

**TC-R5** WHEN a shared App session's tool catalog holds a tool name that cannot be written into
a generated forbid (it contains `"` or `\`) THE SYSTEM SHALL fail to build the session's switch
gates, so the session does not start, instead of leaving that tool without a `tools` forbid.
Proves: Unproven (unit test: vam-orchestrator::brokers::tests::a_tool_name_that_cannot_be_forbidden_stops_the_session)
Status: met
