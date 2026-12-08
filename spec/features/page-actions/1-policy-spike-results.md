# 6a results: no-session policy spike

Spec: `spec/features/page-actions/1-policy-spike.md` (PS-R1 to PS-R11). Line numbers are VAM
`193165b`. Spike code: `crates/vam-orchestrator/src/page_actions_spike.rs`, test-only, on branch
`claude/project-thread-jqcmt0` (PR into `feat/page-actions`, kept open and never merged, so no
spike code reaches `main`).

## Verdict: GO (host session)

A host session with no VM and no workspace gives the same decision as a normal session for a read
MCP tool and a read broker export, keeps deny and ask, and costs about as much as one session-start
catalog seed. A host-started call through a live session's intent path is authorized or suspended
exactly like a guest call and runs the host tool in process. 6b can build on a host session, size
S to M. The fallback (narrow host rule, M to L) is not needed.

## Pass or fail per question (PS-R11)

| Question | Requirement | Test | Result |
|---|---|---|---|
| Host session | PS-R1 catalog and targets with no VM | `ps_host_session_catalog_without_vm` | pass |
| Host session | PS-R3 read MCP tool, same decision | `ps_host_session_read_mcp_decision` | pass |
| Host session | PS-R4 read broker export, same decision | `ps_host_session_read_broker_decision` | pass |
| Host session | PS-R5 deny and ask kept (both tools) | `ps_host_session_deny_and_ask_kept` | pass |
| Host-started intent | PS-R6 AUTHORIZED, token, runs in process | `ps_live_session_host_started_intent_authorized` | pass |
| Host-started intent | PS-R7 SUSPENDED, normal approval request | `ps_live_session_host_started_intent_suspended` | pass |
| Host-started intent | PS-R8 same decision row as a guest call | `ps_live_session_host_started_decision_row` | pass |

"Same decision" compares disposition, token present, approval present, and the decision row
(tool, target, disposition, decided_by, deciding_scope, side_effect). The spike calls every
production function unchanged: the catalog seed of `manager.rs:1352-1484` and the security context
of `brokers.rs:618-688`. The only difference between the two sessions is the session row.

## Timings (PS-R9)

25 runs each, debug build on the CI-sized cloud container, in-memory SQLite. Release builds will be
faster; these are upper bounds.

| Measure | Median | Slowest |
|---|---|---|
| Host session setup (row, run, catalog, targets, policy) | 23.8 ms | 40.2 ms |
| Host session decision, read MCP tool | 20.6 ms | 31.0 ms |
| Host session decision, read broker export | 19.4 ms | 29.9 ms |
| Host-started intent + in-process run (live session, echo broker) | 34.0 ms | 46.0 ms |

Run: `cargo test -p vam-orchestrator --lib page_actions_spike -- --ignored --nocapture`.

## Session assumptions met on the way (PS-R2)

None needs a VM. Each needs a decision or a small change in 6b.

1. **`sessions.vm_id` is `NOT NULL UNIQUE`** (`session.rs:1031`). A host session needs a
   placeholder (`host:<id>` in the spike). 6b: a marker column or its own id scheme.
2. **A session row is a boot request.** It starts `CREATED`/`CREATING` (`session.rs:206`). On
   restart `reconcile.rs:139-200` treats a non-terminal row with no live VM as dead and repairs it;
   `resume.rs:161`, `process_mode.rs:541`, `bin/vamd.rs:810` and the session list routes
   (`api/mod.rs:604`, `:3901`, `:5531`) read every row. 6b must keep host sessions out of these
   (marker plus filter, or end the row `Terminated` right after setup: the policy path does not
   read `observed_state`).
3. **Policy is keyed by a run bound to the session.** `load_session_agent` loads the agent from the
   run spec (`policy_legacy.rs:90-99`); decision rows need `find_run_id_for_session`
   (`security.rs:905`); the budget comes from the run spec (`brokers.rs:642-658`); the App limit
   from the run's App (`brokers.rs:1351-1366`). A host session needs a run row pinning the agent
   version. 6b: a host run per pin refresh (or per pin), recorded like any run.
4. **The MCP plan is written as skill files.** `seed_mcp_skills` creates a folder and writes the
   MCP skill manifests (`mcp_registry.rs:2145-2152`, `:2232`), and the catalog reads them back
   (`session.rs:790`, `manager.rs:1418-1423`). `seed_hsp_skills` does the same (`manager.rs:1375`).
   A scratch folder works; 6b can split the plan from the file write (small).
5. **Identity reads the workspace only without a run** (`manager.rs:308-323`). With a run bound,
   an empty workspace id is fine.
6. **Signing key is per session id from the node keys** (`brokers.rs:674-676`). No VM involved.
7. **Tools are named by guest name**, e.g. `tracker__list_issues` for target
   `mcp:mcp.tracker.example/mcp/list_issues` (`session_targets.rs:177-190`). A pin must store the
   target and map it to the guest name of the host session's catalog.
8. **A host-started call in a live session** must present the run's current lease and the
   catalog's digest as the script digest (`security.rs:1270-1277`); it counts against the run's
   iteration and spend counters (`security.rs:923`) and is journaled like a guest call. Expected,
   but 6c should say so.

## What was not tried

- A real MCP vendor call from a host session: decisions only. The in-process run was proved with
  the echo broker (PS-R6). The MCP run path (`invoke_mcp_tool`, `host_tools.rs:2221`) takes no
  session and was not exercised.
- Release-build timings and a busy node.

## PS-R10

The spike adds one test-only module and one `#[cfg(test)]` line in `lib.rs`. No route, table,
migration or production code changed, so no existing session's decision can change.
