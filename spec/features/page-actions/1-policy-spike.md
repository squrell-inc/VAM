---
feature: page-actions
code: PS
lane: feat/page-actions
phase: 6a
title: No-session policy spike
status: shipped
shipped_at: 2026-12-09
verified_at: 2026-12-08T10:30Z
results: spec/features/page-actions/1-policy-spike-results.md (GO; spike code in VAM PR 344, kept open, never merged)
approved_by: coordinator for Roshan (standing approval 2026-12-08 07:23Z), no open choices
approved_at: 2026-12-08T07:55Z
design: design/pages-actions.md on feat/page-actions; https://claude.ai/artifact/Uk2CXrhYQPBGaozH8auB8P (sections 2, 5, 7 first row, 8 phase 1, 9 questions 1 and 9, appendix)
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # spike code and results; nothing merged to main
new_routes: []
changed_routes: []
pending_owner_choices:
  - Context only, not a dependency of any 6a requirement: allow vamd to re-run a stored read-only call with no session, agreed once at pin (design question 1). Decided for 6b; the spike only informs it.
  - Fallback if no host session works: a narrow host rule, or keep refresh on agent runs (question 9). Decided on the spike note; the spike only recommends.
  - Host-started calls in a live session and a read check with no VM extend tool intent and policy (section 7, first row). Shipping it belongs to 6b and 6c.
locked_decisions_relied_on:
  - Every policy fact is keyed by a session id: `session_tool_catalog` read by `get_tool` (`session.rs:742`), tool targets, `resolve_session_policy` (`security.rs:313-327`), and the signing key, budget and audit ledger in `SessionSecurityContext` (`security.rs:687-757`).
  - `brokers.rs:668` builds `SessionSecurityContext` from store rows only, with no VM call.
  - The call is already host-side: `invoke_mcp_tool` (`host_tools.rs:2221-2257`) needs no session; `invoke_admitted` (`hsp_registry.rs:324`) is session-less and refuses web-labelled brokers.
  - MCP tools are class 3 (write) until the connection owner confirms `readOnlyHint` (`mcp_registry.rs:1714`, `:2030-2035`, owner accept `:3065`); broker exports carry `side_effect` in the approved manifest.
  - Intent outcomes are AUTHORIZED with a capability token or SUSPENDED (`proto/vam/v1/vsock_rpc.proto:332-348`); execute is `ExecuteHostToolRequest` (`:247`).
---

# 6a: No-session policy spike

Notes: line numbers are VAM `193165b`. The spike runs on a dev host and the CI job; it prototypes a
VM-less host session and a host-started intent only far enough to measure them.

## Intent

Find out whether a VM-less "host session" can give a policy decision for one read MCP tool and one
read broker export, and whether vamd can send a host-started call through a live session's intent
path. The result is a go (host session, S to M for 6b) or the fallback (narrow host rule, M to L).

## Out of scope

- Shipping anything: routes, `pin_stored_calls`, call record kinds, consent, floor and caps (6b),
  `outside_actions`, confirm routes (6c).
- Any change to the decision an existing session gets. The session-less re-run itself (owner, question 1).
- Running a vendor write; actions in a host session with no VM (later, tracked).

## Requirements

**PS-R1** WHEN the spike creates a host session for an agent with no workspace and no VM THE SYSTEM
SHALL record whether the session tool catalog and tool targets can be written for it without session start or materializing.
Proves: `ps_host_session_catalog_without_vm` (result in the spike PR body)
Status: met

**PS-R2** WHEN PS-R1 runs THE SYSTEM SHALL list every session assumption met on the way (each step
that needs session start, materializing, a workspace or a VM), with file and line, in the results note.
Proves: results note, section "Session assumptions", read in review
Status: met

**PS-R3** WHEN a host session asks policy about one read MCP tool (owner-confirmed `readOnlyHint`)
that the agent's policy allows with no ask THE SYSTEM SHALL return the same decision a normal session
for that agent and tool returns.
Proves: `ps_host_session_read_mcp_decision`
Status: met

**PS-R4** WHEN a host session asks policy about one broker export with `side_effect` read, on an
approved, enabled, not web-labelled broker, that the agent's policy allows with no ask THE SYSTEM SHALL
return the same decision a normal session for that agent and export returns.
Proves: `ps_host_session_read_broker_decision`
Status: met

**PS-R5** WHEN the agent's policy denies or asks for the tool of PS-R3 or PS-R4 THE SYSTEM SHALL return
deny or ask from the host session, never allow.
Proves: `ps_host_session_deny_and_ask_kept`
Status: met

**PS-R6** WHEN vamd sends a host-started call, caller the session owner, through
`handle_tool_intent_request` of a live session and the policy allows THE SYSTEM SHALL return
AUTHORIZED with a capability token and run the host tool in process with that token.
Proves: `ps_live_session_host_started_intent_authorized`
Status: met

**PS-R7** WHEN the policy of PS-R6 asks THE SYSTEM SHALL return SUSPENDED and raise a normal approval request.
Proves: `ps_live_session_host_started_intent_suspended`
Status: met

**PS-R8** WHEN PS-R6 runs THE SYSTEM SHALL leave the normal decision row for the call, as a guest call does.
Proves: `ps_live_session_host_started_decision_row`
Status: met

**PS-R9** WHEN PS-R3, PS-R4 and PS-R6 run THE SYSTEM SHALL time host-session setup, the policy
decision and the host-started intent, with median and slowest of at least 20 runs each.
Proves: timing rows in the spike PR body
Status: met

**PS-R10** WHEN the spike ends THE SYSTEM SHALL have added no route, no table or migration, and no
change to any decision an existing session gets.
Proves: diff of the spike branch, read in review; existing security tests pass unchanged
Status: met

**PS-R11** WHEN the spike ends THE SYSTEM SHALL state in the results note pass or fail for each
question (host session: PS-R1, PS-R3 to PS-R5; host-started intent: PS-R6 to PS-R8), the timings, the
session assumptions, and go or fallback, with the reason and a size for the fallback.
Proves: results note, read in review
Status: met

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
